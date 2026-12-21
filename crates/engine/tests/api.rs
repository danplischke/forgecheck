//! Exercise the library without starting a CLI subprocess.
use forgecheck_engine::{Request, Status, run};
use std::fs;

#[test]
fn gate_failure_and_missing_input_have_distinct_results() {
    // This integration test has its own process and working directory.
    let old = std::env::current_dir().unwrap();
    let dir = std::env::temp_dir().join(format!("fc-engine-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    fs::write(
        "requirements.toml",
        "[[requirement]]\nid='R1'\ndescription='example'\n",
    )
    .unwrap();
    assert!(run(Request::Verify(Some("unknown"))).is_err());
    let result = run(Request::Verify(None)).unwrap();
    assert!(result.failed);
    let [row] = result.rows.as_slice() else {
        panic!("expected one requirement")
    };
    assert_eq!(row.status, Status::Incomplete);
    assert_eq!(row.id, "R1");
    assert!(!run(Request::Report).unwrap().failed);
    std::env::set_current_dir(old).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn public_api_shape_and_labels_are_stable() {
    use forgecheck_engine::{Report, Row};
    let _: fn(Request<'_>) -> Result<Report, String> = run;
    let row = Row {
        id: String::from("R1"),
        description: String::new(),
        source: None,
        details: vec![],
        status: Status::Verified,
    };
    let Report {
        rows,
        failed,
        diagnostics,
    } = Report {
        rows: vec![row],
        failed: false,
        diagnostics: vec![],
    };
    assert_eq!(rows.len(), 1);
    assert!(!failed && diagnostics.is_empty());
    for (state, label) in [
        (Status::Verified, "verified"),
        (Status::Failed, "failed"),
        (Status::Incomplete, "incomplete"),
    ] {
        assert_eq!(state.label(), label);
    }
    for request in [
        Request::Verify(None),
        Request::VerifyImpacted,
        Request::Report,
        Request::Explain("R1"),
        Request::Impact,
        Request::Next,
    ] {
        match request {
            Request::Verify(_)
            | Request::VerifyImpacted
            | Request::Report
            | Request::Explain(_)
            | Request::Impact
            | Request::Next => {}
        }
    }
}
