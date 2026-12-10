//! `dyno mcp` spoken to as an agent would, on the test plugins in `host/fixtures`.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn fixture(name: &str) -> String {
    let artefacts =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../../build/host/fixtures/{name}_artefacts"));
    ["Release", "RelWithDebInfo", "Debug"]
        .iter()
        .map(|config| artefacts.join(config).join("VST3").join(format!("{name}.vst3")))
        .find(|path| path.exists())
        .unwrap_or_else(|| panic!("{name}.vst3 is not built: run `ninja -C build/host`"))
        .display()
        .to_string()
}

#[test]
fn an_agent_measures_a_plugin_and_sees_its_faults() {
    let mut server = Command::new(env!("CARGO_BIN_EXE_dyno"))
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("dyno mcp starts");
    let mut input = server.stdin.take().unwrap();
    let mut output = BufReader::new(server.stdout.take().unwrap());
    let mut notes: Vec<Value> = Vec::new();
    let mut ask = |message: Value| -> Option<Value> {
        writeln!(input, "{message}").unwrap();
        let id = message.get("id")?.clone();
        // Notifications may come first; the answer is the line with the request's id.
        loop {
            let mut line = String::new();
            output.read_line(&mut line).unwrap();
            let read: Value = serde_json::from_str(&line).unwrap();
            if read["id"] == id {
                return Some(read);
            }
            notes.push(read);
        }
    };

    let init = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}))
    .unwrap();
    assert_eq!(init["result"]["serverInfo"]["name"], "plugin-dyno");
    ask(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));

    let tools = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for tool in [
        "list_plugins",
        "describe_plugin",
        "measure",
        "run_spec",
        "read_report",
        "curve",
    ] {
        assert!(names.contains(&tool), "{tool} in {names:?}");
    }

    let out = std::env::temp_dir().join(format!("dyno-mcp-test-{}", std::process::id()));
    let measured = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "measure", "arguments": {"kind": "step", "plugin": fixture("DynoCompFaulty"), "out": out},
        "_meta": {"progressToken": "step"}}}))
    .unwrap();
    let content = measured["result"]["content"].as_array().unwrap();
    let first = content[0]["text"].as_str().unwrap();
    assert!(
        first.contains("Attack overshoot: 4.48 dB, over its limit of 1 dB by 3.48 dB")
            && first.contains("[attack.overshoot_db]")
            && first.contains("[release.undershoot_db]"),
        "{first}"
    );
    assert!(content.iter().any(|c| c["type"] == "image"), "a picture comes back");

    // The JSON is the compact form, small enough to read whole, and the report is on disk for a closer look.
    let json = content[1]["text"].as_str().unwrap();
    assert!(json.len() < 8000, "{} bytes", json.len());
    let compact: serde_json::Value = serde_json::from_str(json).unwrap();
    assert!(
        compact["findings"][0]
            .as_str()
            .unwrap()
            .contains("[release.undershoot_db]")
    );
    assert!(out.join("report.json").exists() && out.join("compact.json").exists());
    // Named as dyno measure names it, so its files are where the command line's would be.
    let written: Value = serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap();
    assert_eq!(written["measurements"][0]["name"], "Level step");
    assert!(out.join("level-step.gain.svg").exists());
    // By its kind too, as before.
    let closer = ask(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {
        "name": "curve", "arguments": {"dir": out, "measurement": "step", "figure": "gain",
            "trace": "DynoCompFaulty", "from": 0.45, "to": 0.6, "points": 20}}}))
    .unwrap();
    let text = closer["result"]["content"][0]["text"].as_str().unwrap();
    let slice: serde_json::Value = serde_json::from_str(text).unwrap_or_else(|e| panic!("{e}: {text}"));
    let points = slice["points"].as_array().unwrap();
    assert_eq!(points.len(), 20, "{slice}");
    assert!(points.iter().all(|p| (0.45..=0.6).contains(&p[0].as_f64().unwrap())));
    // The overshoot's dip lies in this stretch.
    assert!(slice["dip"][1].as_f64().unwrap() < -17.0, "{slice}");
    let _ = std::fs::remove_dir_all(&out);

    let refused = ask(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
        "name": "measure", "arguments": {"kind": "step", "plugin": fixture("DynoCrash")}}}))
    .unwrap();
    assert_eq!(refused["result"]["isError"], true, "a crash is an error, never a pass");

    let listed = ask(json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {
        "name": "list_plugins", "arguments": {"format": "VST3"}}}))
    .unwrap();
    assert_eq!(
        listed["result"]["isError"], true,
        "a format it does not know is not an empty list"
    );

    drop(ask);
    let progress: Vec<&str> = notes
        .iter()
        .filter(|n| n["method"] == "notifications/progress" && n["params"]["progressToken"] == "step")
        .filter_map(|n| n["params"]["message"].as_str())
        .collect();
    assert!(
        progress.iter().any(|m| m.starts_with("measuring")),
        "progress came first: {progress:?}"
    );

    drop(input);
    server.wait().unwrap();
}
