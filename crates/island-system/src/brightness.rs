//! Brightness of the built-in display, through WMI (namespace `root\wmi`).
//! <https://learn.microsoft.com/windows/win32/wmicoreprov/wmimonitorbrightness>
//! <https://learn.microsoft.com/windows/win32/wmicoreprov/wmisetbrightness-method-in-class-wmimonitorbrightnessmethods>
//! <https://learn.microsoft.com/windows/win32/wmicoreprov/wmimonitorbrightnessevent>
//!
//! External monitors do not appear here; brightness is then reported as
//! unavailable. Two threads: one executes changes, one waits for events.

use std::mem::ManuallyDrop;
use std::sync::mpsc::{channel, Sender};

use windows::core::{w, Result, BSTR, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4, VT_UI1,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator,
    WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
};

use crate::wait::init_com;
use crate::{Event, Out};

/// How long one WMI answer may take before brightness counts as unavailable.
const QUERY_TIMEOUT_MS: i32 = 3000;
const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

fn connect() -> Result<IWbemServices> {
    // SAFETY: standard COM activation and proxy configuration on this thread.
    unsafe {
        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let services = locator.ConnectServer(
            &BSTR::from("ROOT\\WMI"),
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )?;
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        Ok(services)
    }
}

fn next(e: &IEnumWbemClassObject, timeout_ms: i32) -> Option<IWbemClassObject> {
    let mut objects = [None];
    let mut returned = 0u32;
    // SAFETY: one-element output array and a valid count pointer.
    let hr = unsafe { e.Next(timeout_ms, &mut objects, &mut returned) };
    if hr.is_ok() && returned == 1 {
        objects[0].take()
    } else {
        None
    }
}

fn first(services: &IWbemServices, query: &str) -> Option<IWbemClassObject> {
    // SAFETY: valid strings; semisynchronous so `next` can time out.
    let e = unsafe {
        services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }
    .ok()?;
    next(&e, QUERY_TIMEOUT_MS)
}

fn get(object: &IWbemClassObject, name: PCWSTR) -> Option<VARIANT> {
    let mut v = VARIANT::default();
    // SAFETY: valid name and out pointer.
    unsafe { object.Get(name, 0, &mut v, None, None) }.ok()?;
    Some(v)
}

fn number(vt: windows::Win32::System::Variant::VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: value,
            }),
        },
    }
}

fn read(services: &IWbemServices) -> Option<u8> {
    let object = first(
        services,
        "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active = TRUE",
    )?;
    let v = get(&object, w!("CurrentBrightness"))?;
    i32::try_from(&v).ok().map(|b| b.clamp(0, 100) as u8)
}

fn set(services: &IWbemServices, percent: u8) -> Option<()> {
    let instance = first(
        services,
        "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active = TRUE",
    )?;
    let path = BSTR::try_from(&get(&instance, w!("__PATH"))?).ok()?;
    // SAFETY: plain WMI calls with valid pointers; in-parameters are built
    // from the method's own signature: WmiSetBrightness(uint32 Timeout,
    // uint8 Brightness), timeout in seconds, brightness in percent.
    unsafe {
        let mut class = None;
        services
            .GetObject(
                &BSTR::from("WmiMonitorBrightnessMethods"),
                Default::default(),
                None,
                Some(&mut class),
                None,
            )
            .ok()?;
        let mut signature = None;
        class?
            .GetMethod(
                w!("WmiSetBrightness"),
                0,
                &mut signature,
                std::ptr::null_mut(),
            )
            .ok()?;
        let args = signature?.SpawnInstance(0).ok()?;
        args.Put(
            w!("Timeout"),
            0,
            &number(VT_I4, VARIANT_0_0_0 { lVal: 0 }),
            0,
        )
        .ok()?;
        args.Put(
            w!("Brightness"),
            0,
            &number(VT_UI1, VARIANT_0_0_0 { bVal: percent }),
            0,
        )
        .ok()?;
        services
            .ExecMethod(
                &path,
                &BSTR::from("WmiSetBrightness"),
                Default::default(),
                None,
                &args,
                None,
                None,
            )
            .ok()
    }
}

pub(crate) fn start(out: Out) -> Sender<u8> {
    let (tx, rx) = channel::<u8>();
    let events_out = out.clone();
    std::thread::spawn(move || {
        init_com();
        let Ok(services) = connect() else {
            out.send(Event::Brightness(None));
            return;
        };
        let now = read(&services);
        out.send(Event::Brightness(now));
        if now.is_none() {
            return;
        }
        while let Ok(mut percent) = rx.recv() {
            // A dragged slider sends many values: only the newest matters.
            while let Ok(newer) = rx.try_recv() {
                percent = newer;
            }
            if set(&services, percent).is_none() {
                out.send(Event::BrightnessFailed("Windows refused"));
                out.send(Event::Brightness(read(&services)));
            }
        }
    });
    std::thread::spawn(move || {
        init_com();
        let Ok(services) = connect() else { return };
        // SAFETY: valid strings; the enumerator blocks in `next` until an event.
        let events = unsafe {
            services.ExecNotificationQuery(
                &BSTR::from("WQL"),
                &BSTR::from("SELECT * FROM WmiMonitorBrightnessEvent"),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        };
        let Ok(events) = events else { return };
        loop {
            let Some(event) = next(&events, WBEM_INFINITE) else {
                // The subscription broke; stop rather than spin.
                return;
            };
            if let Some(b) = get(&event, w!("Brightness")).and_then(|v| i32::try_from(&v).ok()) {
                events_out.send(Event::Brightness(Some(b.clamp(0, 100) as u8)));
            }
        }
    });
    tx
}
