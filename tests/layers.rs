use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn request(project: &Path, command: Value, success: bool) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_atk-vector-cli"))
        .arg("--project")
        .arg(project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(command.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(output.status.success(), success, "{reply}");
    reply["result"].clone()
}

#[test]
fn editor_job_keeps_vector_edits_and_export_reply_across_cli_invocations() {
    let root = std::env::temp_dir().join(format!("atk-vector-editor-job-{}", std::process::id()));
    let submit = json!({"command":"batch_submit","id":"render-drawing","commands":[
        {"command":"resize","width":40,"height":30},
        {"command":"export_svg","output_path":"drawing.svg"},
        {"command":"resize","width":0,"height":30},
        {"command":"resize","width":90,"height":80}
    ]});
    assert_eq!(request(&root, submit.clone(), true)["id"], "render-drawing");
    let status_request = json!({"command":"batch_status","id":"render-drawing"});
    let started = Instant::now();
    let status = loop {
        let status = request(&root, status_request.clone(), true);
        if status["state"] == "failed" {
            break status;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{status}");
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status["failed_command"], 3);
    assert_eq!(status["saved_revision"], 1);
    assert_eq!(request(&root, submit, true)["state"], "failed");
    let receipt = request(&root, json!({"command":"batch_status","id":"render-drawing","reply":2}), true);
    assert_eq!(receipt["reply"]["ok"], true);
    assert!(fs::read_to_string(root.join("drawing.svg")).unwrap().contains("<svg"));
    let drawing = request(&root, json!({"command":"inspect"}), true);
    assert_eq!(drawing["width"], 40);
    assert_eq!(drawing["revision"], 1);
    assert_eq!(request(&root, json!({"command":"editor_lease","action":"close_when_idle"}), true)["closing"], true);
}

#[test]
fn contours_resolve_mirrored_holes_and_preserve_open_paths() {
    let root = std::env::temp_dir().join(format!("atk-contours-{}", std::process::id()));
    let geometry = "M0 0h20v20h-20z M5 5v10h10v-10z M1 2L3 4";
    request(
        &root,
        json!({"command":"put","shape":{"id":"plate","type":"path","d":geometry,"transform":[-1,0,0,1,50,0]}}),
        true,
    );
    let result = request(&root, json!({"command":"contours","id":"plate"}), true);
    let paths = result["contours"].as_array().unwrap();
    assert_eq!(paths.len(), 3);
    assert_eq!(paths.iter().filter(|p| p["hole"] == true).count(), 1);
    let line = paths.iter().find(|p| p["closed"] == false).unwrap();
    assert_eq!(line["points"], json!([[49.0, 2.0], [47.0, 4.0]]));
    request(
        &root,
        json!({"command":"contours","id":"plate","tolerance":0}),
        false,
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn grouped_symbol_contours_keep_part_identity_and_use_artboard_tolerance() {
    let root = std::env::temp_dir().join(format!("atk-group-contours-{}", std::process::id()));
    request(
        &root,
        json!([
            {"command":"define_symbol","id":"disc","parts":[{"id":"rim","type":"ellipse","cx":0,"cy":0,"rx":2,"ry":2}]},
            {"command":"put","shape":{"id":"wheel","type":"instance","symbol":"disc","transform":[10,0,0,10,40,30]}},
            {"command":"put","shape":{"id":"axle","type":"path","d":"M0 0L1 0"}},
            {"command":"group","id":"assembly","shapes":["wheel","axle"]}
        ]),
        true,
    );
    let query = |tolerance| {
        request(
            &root,
            json!({"command":"contours","id":"assembly","tolerance":tolerance}),
            true,
        )
    };
    let coarse = query(1.0);
    let fine = query(0.01);
    let rim = &fine["contours"][0];
    assert_eq!(rim["shape"], "wheel");
    assert_eq!(rim["part"], "rim");
    let points = rim["points"].as_array().unwrap();
    assert!(points.len() > coarse["contours"][0]["points"].as_array().unwrap().len());
    assert!(points.contains(&json!([60.0, 30.0])));
    assert_eq!(fine["contours"][1]["shape"], "axle");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn grouped_shadow_tracks_its_mask_and_boolean_results_stay_independent() {
    let root = std::env::temp_dir().join(format!("atk-shadow-{}", std::process::id()));
    let rect = |id: &str, x: i32| json!({"command":"put","shape":{"type":"rect","id":id,"x":x,"y":0,"width":20,"height":10}});
    request(
        &root,
        json!([
            rect("wing",0), rect("mask",10),
            {"command":"clip","id":"wing","source":"mask"},
            {"command":"group","id":"pair","shapes":["wing","mask"]},
            {"command":"duplicate","id":"pair","new_id":"copy"},
            {"command":"transform","id":"copy","scale":[-1,1],"translate":[60,0]},
            {"command":"boolean","op":"intersect","id":"cut","left":"wing","right":"mask"}
        ]),
        true,
    );
    let bounds = |id: &str| request(&root, json!({"command":"bounds","id":id}), true);
    assert_eq!(
        bounds("copy/wing"),
        json!({"x":40.0,"y":0.0,"width":10.0,"height":10.0})
    );
    request(
        &root,
        json!({"command":"transform","id":"mask","translate":[30,0]}),
        true,
    );
    assert!(bounds("wing").is_null());
    assert_eq!(bounds("cut")["width"], 10.0);
    let hits = request(&root, json!({"command":"hit_test","x":15,"y":5}), true);
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["id"], "cut");
    request(
        &root,
        json!({"command":"clip","id":"mask","source":"wing"}),
        false,
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn instances_follow_definition_edits_through_save_and_duplicate() {
    let root = std::env::temp_dir().join(format!("atk-symbol-{}", std::process::id()));
    request(
        &root,
        json!([
            {"command":"define_symbol","id":"cap","parts":[{"id":"rim","type":"rect","x":0,"y":0,"width":8,"height":4,"fill":"#ff0000"}]},
            {"command":"put","shape":{"id":"one","type":"instance","symbol":"cap","transform":[1,0,0,1,12,7]}},
            {"command":"duplicate","id":"one","new_id":"two"},
            {"command":"transform","id":"two","translate":[10,0]},
            {"command":"set_symbol_fill","symbol":"cap","part":"rim","fill":"#eef011"}
        ]),
        true,
    );
    let svg = request(&root, json!({"command":"export_svg"}), true);
    assert_eq!(svg.as_str().unwrap().matches("#eef011").count(), 2);
    assert_eq!(
        request(&root, json!({"command":"bounds","id":"two"}), true)["x"],
        22.0
    );
    let hits = request(&root, json!({"command":"hit_test","x":13,"y":8}), true);
    assert_eq!(hits[0]["id"], "one");
    request(&root, json!({"command":"remove_symbol","id":"cap"}), false);
    request(
        &root,
        json!({"command":"put","shape":{"id":"bad","type":"instance","symbol":"missing"}}),
        false,
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_drawing_retains_order_and_failed_layer_edits_roll_back() {
    let root = std::env::temp_dir().join(format!(
        "atk-vector-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let dir = root.join(".vector/sessions/default");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("document.json");
    let shape = |id: &str| json!({"id":id,"type":"rect","x":0,"y":0,"width":10,"height":10});
    let legacy =
        json!({"version":1,"width":32,"height":32,"shapes":[shape("back"),shape("front")]})
            .to_string();
    fs::write(&path, &legacy).unwrap();
    let loaded = request(&root, json!({"command":"inspect"}), true);
    assert_eq!(loaded["layers"][0]["shapes"][1]["id"], "front");
    assert_eq!(fs::read_to_string(&path).unwrap(), legacy);

    request(
        &root,
        json!([
            {"command":"create_layer","id":"ink","name":"Ink"},
            {"command":"move_shape","id":"front","layer":"ink","index":0},
            {"command":"move_layer","id":"ink","index":0},
            {"command":"update_layer","id":"ink","locked":true}
        ]),
        true,
    );
    let before = fs::read(&path).unwrap();
    let saved: Value = serde_json::from_slice(&before).unwrap();
    assert_eq!(saved["version"], 2);
    assert_eq!(saved["layers"][0]["shapes"][0]["id"], "front");
    request(
        &root,
        json!([
            {"command":"remove","id":"back"},
            {"command":"move_shape","id":"front","layer":"artwork","index":0}
        ]),
        false,
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsupported_export_selectors_leave_the_saved_artboard_unchanged() {
    let root = std::env::temp_dir().join(format!("atk-export-selector-{}", std::process::id()));
    request(&root, json!({"command":"resize","width":64,"height":32}), true);
    let document = root.join(".vector/sessions/default/document.json");
    let before = fs::read(&document).unwrap();

    request(
        &root,
        json!([
            {"command":"resize","width":16,"height":16},
            {"command":"export_svg","id":"normal-badge"}
        ]),
        false,
    );

    let svg = request(&root, json!({"command":"export_svg"}), true);
    assert!(svg.as_str().unwrap().contains("width=\"64\" height=\"32\""));
    assert_eq!(fs::read(&document).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saved_edits_advance_the_document_revision() {
    let root = std::env::temp_dir().join(format!("atk-revision-{}", std::process::id()));
    let shape = |id: &str| json!({"id":id,"type":"rect","x":0,"y":0,"width":10,"height":10});
    request(&root, json!({"command":"put","shape":shape("first")}), true);
    assert_eq!(request(&root, json!({"command":"inspect"}), true)["revision"], 1);

    request(
        &root,
        json!([{"command":"put","shape":shape("second")},{"command":"remove","id":"missing"}]),
        false,
    );
    assert_eq!(request(&root, json!({"command":"inspect"}), true)["revision"], 1);

    request(
        &root,
        json!([{"command":"put","shape":shape("second")},{"command":"put","shape":shape("third")}]),
        true,
    );
    assert_eq!(request(&root, json!({"command":"inspect"}), true)["revision"], 2);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn registered_profiles_compare_shared_extents_and_keep_the_document_intact() {
    let root = std::env::temp_dir().join(format!("atk-registration-{}", std::process::id()));
    let sheet = json!([
        {"command":"put","shape":{"id":"top","type":"path","d":"M10 20h10v20h-10z M12 24v4h2v-4z"}},
        {"command":"put","shape":{"id":"side","type":"path","d":"M10 50h10v-5h-10z"}},
        {"command":"put","shape":{"id":"front","type":"path","d":"M50 40L40 30"}}
    ]);
    request(&root, sheet, true);
    let initial = request(&root, json!({"command":"inspect"}), true);
    let mut query = json!({"command":"registered_contours","tolerance_mm":0.25,"views":[
        {"name":"top","origin":[10,20],"axes":["X","Y"],"mm_per_unit":5,"profiles":{"plate":"top"}},
        {"name":"side","origin":[10,50],"axes":["X","-Z"],"mm_per_unit":5,"profiles":{"plate":"side"}},
        {"name":"front","origin":[50,40],"axes":["-Y","-Z"],"mm_per_unit":2.5,"profiles":{"mark":"front"}}
    ]});
    let data = request(&root, query.clone(), true);
    assert_eq!(data["consistent"], true);
    assert_eq!(data["checks"].as_array().unwrap().len(), 1);
    let profiles = &data["profiles"];
    let rings = profiles[0]["contours"].as_array().unwrap();
    assert_eq!(rings.iter().filter(|p| p["hole"] == true).count(), 1);
    assert_eq!(profiles[1]["axis"], "Y");
    assert_eq!(profiles[1]["uv"], json!(["Z","X"]));
    assert_eq!(profiles[1]["bounds"], json!([[0.0,0.025],[0.0,0.05]]));
    assert_eq!(profiles[2]["contours"][0]["closed"], false);
    assert_eq!(profiles[2]["contours"][0]["points"], json!([[0.0,0.0],[0.025,0.025]]));

    query["views"][1]["origin"][0] = json!(11);
    let shifted = request(&root, query.clone(), true);
    assert_eq!(shifted["consistent"], false);
    assert_eq!(shifted["checks"][0]["axis"], "X");
    assert_eq!(shifted["checks"][0]["delta_mm"][0], -5.0);
    query["views"][1]["profiles"] = json!({"other":"side"});
    assert_eq!(request(&root, query.clone(), true)["consistent"], Value::Null);

    for (field, value) in [
        ("axes", json!(["Y","-Y"])),
        ("axes", json!(["A","Z"])),
        ("origin", json!([42])),
        ("name", json!("front")),
        ("profiles", json!({})),
        ("mm_per_unit", json!(0.0)),
    ] {
        let mut invalid = query.clone();
        invalid["views"][0][field] = value;
        request(&root, invalid, false);
    }
    assert_eq!(initial, request(&root, json!({"command":"inspect"}), true));
    fs::remove_dir_all(root).unwrap();
}

fn mcp_request(root: &Path, name: &str, arguments: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_atk-vector-cli"))
        .arg("--project")
        .arg(root)
        .arg("--mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let packet = json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":name,"arguments":arguments}});
    writeln!(child.stdin.take().unwrap(), "{packet}").unwrap();
    let output = child.wait_with_output().unwrap();
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = response["result"]["content"][0]["text"].as_str().unwrap();
    let reply: Value = serde_json::from_str(text).unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    reply["result"].clone()
}

#[test]
fn saved_registration_checks_interior_datums_after_edit_and_reopen() {
    let root = std::env::temp_dir().join(format!("atk-landmarks-{}", std::process::id()));
    let sheet = json!([
        {"command":"put","shape":{"id":"top","type":"path","d":"M0 0h100v60h-100z"}},
        {"command":"put","shape":{"id":"side","type":"path","d":"M0 200h100v-60h-100z"}},
        {"command":"put","shape":{"id":"a-top","type":"path","d":"M19 30h2"}},
        {"command":"put","shape":{"id":"b-top","type":"path","d":"M49 30h2"}},
        {"command":"put","shape":{"id":"a-side","type":"path","d":"M19 160h2"}},
        {"command":"put","shape":{"id":"b-side","type":"path","d":"M49 160h2"}}
    ]);
    request(&root, sheet, true);
    let registration = json!({
        "views":[
            {"name":"top","axes":["X","Y"],"origin":[0,0],"mm_per_unit":1,"profiles":{"panel":"top"}},
            {"name":"side","axes":["X","-Z"],"origin":[0,200],"mm_per_unit":1,"profiles":{"panel":"side"}}
        ],
        "features":{"panel":{"role":"housing","material":"amber"}},
        "tolerance_mm":0.1,
        "landmarks":{
            "a":{"marks":{"top":"a-top","side":"a-side"},"target_mm":[20,30,40]},
            "b":{"marks":{"top":"b-top","side":"b-side"}}
        },
        "distances":[{"from":"a","to":"b","length_mm":30}]
    });
    let set = json!({"registration":registration});
    assert_eq!(mcp_request(&root, "set_registration", set)["consistent"], true);
    let recipe = json!({"command":"query_registration"});
    let saved = request(&root, recipe.clone(), true);
    assert_eq!(saved["features"], registration["features"]);
    let camera = json!({"eye_m":[0.02,0.03,1.04],"target_m":[0.02,0.03,0.04],"up":[0,1,0],
        "principal_px":[400,300],"focal_px":1000});
    let query = json!({"command":"registered_contours","camera":camera});
    let result = request(&root, query.clone(), true);
    let via_mcp = mcp_request(&root, "registered_contours", json!({"camera":camera}));
    assert_eq!(result, via_mcp);
    assert_eq!(result["landmarks_m"]["a"], json!([0.02,0.03,0.04]));
    assert_eq!(result["guide"]["points_px"]["b"], json!([430.0,300.0]));
    assert_eq!(result["features"], registration["features"]);
    assert_eq!(result["consistent"], true);
    let mut invalid = query.clone();
    invalid["camera"]["up"] = json!([0,0,1]);
    request(&root, invalid, false);
    let mut wrong = json!({"command":"set_registration","registration":registration});
    wrong["registration"]["landmarks"]["a"]["marks"]["side"] = json!("missing");
    request(&root, wrong, false);
    assert_eq!(request(&root, recipe.clone(), true), saved);

    request(&root, json!({"command":"transform","id":"a-side","translate":[2,0]}), true);
    let moved = mcp_request(&root, "registered_contours", json!({}));
    assert_eq!(moved["checks"][0]["pass"], true);
    assert_eq!(moved["constraints"][0]["spread_mm"], 2.0);
    assert_eq!(moved["constraints"][0]["pass"], false);
    assert_eq!(moved["constraints"][6]["pass"], false);
    assert_eq!(moved["consistent"], false);

    request(&root, json!({"command":"remove","id":"a-side"}), true);
    request(&root, query, false);
    assert_eq!(request(&root, recipe.clone(), true), saved);
    request(&root, json!({"command":"clear_registration"}), true);
    assert_eq!(request(&root, recipe, true), Value::Null);
    fs::remove_dir_all(root).unwrap();
}
