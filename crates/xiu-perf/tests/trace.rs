#[test]
fn workers_and_dispatch_survive_export() {
    xiu_perf::start().unwrap();
    assert_eq!(
        xiu_perf::start().unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    let dispatch = xiu_perf::input::dispatch();
    let mark = xiu_perf::input::current().unwrap();
    drop(dispatch);
    assert!(xiu_perf::input::current().is_none());
    std::thread::spawn(move || {
        xiu_perf::since("write", Some(mark));
        for i in 0..2049 {
            xiu_perf::counter("bytes", i)
        }
    })
    .join()
    .unwrap();
    xiu_perf::input::presented();
    let file = std::env::temp_dir().join(format!("xiu-test-{}.json", std::process::id()));
    let table = xiu_perf::finish(&file, "test").unwrap();
    assert_eq!(table, xiu_perf::summary(&file).unwrap());
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    std::fs::remove_file(file).unwrap();
    assert_eq!(json["metadata"]["histograms"]["bytes"][1], 1);
    assert_eq!(json["metadata"]["histograms"]["bytes"][12], 1);
    let events = json["traceEvents"].as_array().unwrap();
    assert_eq!(events.iter().filter(|e| e["name"] == "bytes").count(), 2049);
    let event = |name: &str| events.iter().find(|e| e["name"] == name).unwrap();
    assert_ne!(event("write")["tid"], event("input.dispatch")["tid"]);
    assert_eq!(event("input.to_present_estimate")["ph"], "X");
}

use serde_json::{Value, json};
use xiu_perf::Check;

fn echo(us: usize, period: usize) -> Value {
    let mut events = Vec::new();
    let mut span = |name, ts, dur| {
        events.push(
            json!({"name":name,"ts":ts,"dur":(dur != 0).then_some(dur),"pid":1,"tid":1,
            "ph":if dur == 0 { "C" } else { "X" },"args":{"value":1}}),
        );
    };
    span("run.frames", 0, 100 * period);
    for i in 0..100 {
        let t = i * period;
        span("key.to_prepared", t, us);
        span("input.encode", t, 1);
        span("term.parse", t + 1, 1);
        span("layout.viewport", t + 2, us - 2);
        span("draw_list.build", t + 2, us - 2);
        span("gpu.submit", t + us, 1);
        span("frame.bytes", t + us + 1, 0);
        span("queue.bytes", t + us + 1, 0);
    }
    json!({"traceEvents":events,"metadata":{"git":"abc","scenario":"echo",
        "os":std::env::consts::OS,"arch":std::env::consts::ARCH,"cpus":1,
        "build":"release","elapsed_us":100*period,"dropped":0}})
}

#[test]
fn gate_checks_each_trace_then_takes_run_medians() {
    let file = std::env::temp_dir().join(format!("xiu-gate-{}.json", std::process::id()));
    let check = |runs: &[&Value]| {
        let mut check = Check::default();
        for trace in runs {
            std::fs::write(&file, serde_json::to_vec(trace).unwrap()).unwrap();
            check.file(&file)?;
        }
        check.verdict()
    };
    let good = echo(10, 20);
    let slow = echo(20000, 21000);
    assert!(check(&[&good]).unwrap().contains("PASS echo"));
    assert!(check(&[&good, &slow, &good]).unwrap().contains("p95=10.00"));
    let error = check(&[&slow, &good, &slow]).unwrap_err().to_string();
    assert!(
        error.contains("FAIL echo")
            && error.contains("p95=20000.00")
            && error.contains("limits p95 <=")
    );
    assert!(check(&[&good, &slow]).is_err());
    assert!(
        check(&[&echo(10, 20000)]).is_err(),
        "slow submission or idle time"
    );

    for (field, value) in [
        ("dropped", json!(1)),
        ("build", json!("debug")),
        ("scenario", json!("other")),
        ("os", json!("elsewhere")),
        ("arch", json!("foreign")),
        ("elapsed_us", json!(-1)),
    ] {
        let mut bad = good.clone();
        bad["metadata"][field] = value;
        assert!(check(&[&good, &good, &bad]).is_err(), "{field}");
        if field == "dropped" {
            assert!(xiu_perf::summary(&file).is_err());
        }
    }
    let mut short = good.clone();
    short["traceEvents"]
        .as_array_mut()
        .unwrap()
        .truncate(1 + 99 * 8);
    assert!(check(&[&short]).is_err());
    for index in 0..=8 {
        let mut missing = good.clone();
        missing["traceEvents"].as_array_mut().unwrap().remove(index);
        assert!(check(&[&missing]).is_err(), "missing event {index}");
    }
    let mut misplaced = good.clone();
    misplaced["traceEvents"][4]["ts"] = json!(123.);
    assert!(check(&[&misplaced]).is_err());
    let raw = good.to_string();
    for bad in [
        raw[..raw.len() - 1].to_owned(),
        raw.replace("\"dur\":10,", "\"dur\":NaN,"),
    ] {
        std::fs::write(&file, bad).unwrap();
        assert!(Check::default().file(&file).is_err());
    }
    std::fs::remove_file(file).unwrap();
}
