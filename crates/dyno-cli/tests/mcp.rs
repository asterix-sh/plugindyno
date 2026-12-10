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
    for tool in ["list_plugins", "describe_plugin", "measure", "run_spec", "read_report"] {
        assert!(names.contains(&tool), "{tool} in {names:?}");
    }

    let measured = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
        "name": "measure", "arguments": {"kind": "step", "plugin": fixture("DynoCompFaulty")},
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

    let refused = ask(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
        "name": "measure", "arguments": {"kind": "step", "plugin": fixture("DynoCrash")}}}))
    .unwrap();
    assert_eq!(refused["result"]["isError"], true, "a crash is an error, never a pass");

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
