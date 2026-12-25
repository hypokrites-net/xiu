#[test]
fn parse_measures_chunks_without_content() {
    let mut term = xiu_term::Term::new(Default::default());
    xiu_perf::start().unwrap();
    term.advance_at(42, b"private terminal text");
    let path = std::env::temp_dir().join(format!("term-perf-{}.json", std::process::id()));
    let table = xiu_perf::finish(&path, "parser").unwrap();
    let json = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    assert!(table.contains("term.parse (us)"));
    assert!(!json.contains("private terminal text"));
}
