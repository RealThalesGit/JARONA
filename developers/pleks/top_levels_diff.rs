use std::collections::BTreeSet;

const MAX_KEPT: usize = 8;

#[derive(Clone, Debug, Default, PartialEq)]
struct TopLevels {
    started: bool,
    functions: usize,
    live: BTreeSet<u64>,
}

fn keep(kept: &mut Vec<(TopLevels, usize)>, now: TopLevels, image: usize) {
    if now.live.is_empty() {
        return;
    }
    if let Some(old) = kept.iter_mut().find(|(old, _)| old.live.is_subset(&now.live)) {
        if now.live.len() > old.0.live.len() || now.functions > old.0.functions {
            *old = (now, image);
        }
    } else if kept.len() < MAX_KEPT && !kept.iter().any(|(old, _)| now.live.is_subset(&old.live)) {
        kept.push((now, image));
    }
}

/// report::add
#[derive(Default)]
struct Report {
    functions: usize,
    same: usize,
    alike: usize,
    cleaned: usize,
    unreadable: usize,
    other_release: bool,
}
impl Report {
    fn add(&mut self, r: Report) {
        self.functions += r.functions;
        self.same += r.same;
        self.alike += r.alike;
        self.cleaned += r.cleaned;
        self.unreadable += r.unreadable;
        self.other_release |= r.other_release;
    }
    fn is_ok(&self) -> bool {
        self.unreadable == 0
    }
}

fn seen(functions: usize, live: &[u64]) -> TopLevels {
    TopLevels { started: true, functions, live: live.iter().copied().collect() }
}

fn main() {
    // the same sequence as the unit test in watch.rs, but printing the trace
    let seq = [
        seen(5, &[]),
        seen(1, &[1]),
        seen(9, &[1]),
        seen(7, &[1]),
        seen(7, &[]),
        seen(12, &[2]),
        seen(13, &[2, 3]),
        seen(20, &[3]),
    ];
    let mut kept = Vec::new();
    for (n, s) in seq.into_iter().enumerate() {
        keep(&mut kept, s, n);
        let ids: Vec<usize> = kept.iter().map(|k| k.1).collect();
        println!("after image {n}: kept = {ids:?}");
    }
    let final_ids: Vec<usize> = kept.iter().map(|k| k.1).collect();
    println!("final kept = {final_ids:?}");
    assert_eq!(final_ids, [2, 6], "must match watch.rs's unit test");

    // report
    let mut r = Report::default();
    for _ in 0..3 {
        let mut part = Report::default();
        part.functions = 4;
        part.same = 2;
        part.alike = 1;
        part.unreadable = 0;
        part.other_release = true;
        r.add(part);
    }
    println!(
        "merged report: functions={} same={} alike={} unreadable={} other_release={} is_ok={}",
        r.functions, r.same, r.alike, r.unreadable, r.other_release, r.is_ok()
    );
}