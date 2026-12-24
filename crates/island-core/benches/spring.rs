use criterion::{criterion_group, criterion_main, Criterion};
use island_core::{hit_test_bar, hit_test_panel, target_for, Mode, MorphMirror, Tuning};
use std::hint::black_box;

fn bench(c: &mut Criterion) {
    let tuning = Tuning::default();

    c.bench_function("mirror_shape_and_hit_test", |b| {
        let mut m = MorphMirror::at_rest(target_for(Mode::Compact));
        m.retarget(target_for(Mode::Expanded), &tuning, 0.0);
        let mut t = 0.0f64;
        b.iter(|| {
            t += 0.0001;
            let shape = m.shape(black_box(t));
            black_box((
                hit_test_bar(&shape, 100.0, 16.0),
                hit_test_panel(&shape, 200.0, 40.0),
            ))
        });
    });

    c.bench_function("mirror_retarget", |b| {
        let mut m = MorphMirror::at_rest(target_for(Mode::Compact));
        let mut t = 0.0f64;
        let mut i = 0usize;
        b.iter(|| {
            t += 0.03;
            i += 1;
            black_box(m.retarget(target_for(Mode::ALL[i % Mode::ALL.len()]), &tuning, t))
        });
    });

    c.bench_function("mirror_settle_time", |b| {
        let mut m = MorphMirror::at_rest(target_for(Mode::Compact));
        m.retarget(target_for(Mode::Expanded), &tuning, 0.0);
        b.iter(|| black_box(m.settle_time(0.25)));
    });
}

criterion_group!(benches, bench);
criterion_main!(benches);
