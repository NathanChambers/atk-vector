mod build_identity;
mod editor_jobs;
#[allow(dead_code)]
mod mcp;

mod raster;

use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    ffi::OsString,
    io::{self, Read},
    path::{Path, PathBuf},
    process::ExitCode,
};
use atk_vector::{
    BooleanOp, Document, Layer, LayerChanges, Paint, RegisteredView, Result, Shape, Transform, session_dir,
    GuideCamera, Registration,
};

macro_rules! define_commands {
    ($($variant:ident $( { $($(#[$attribute:meta])* $field:ident: $kind:ty),* $(,)? } )?),* $(,)?) => {
        #[derive(Deserialize)]
        #[serde(tag = "command", rename_all = "snake_case")]
        enum Command {
            $($variant $( { $($(#[$attribute])* $field: $kind),* } )?),*
        }

        fn command_names() -> Vec<String> {
            vec![$(command_name(stringify!($variant))),*]
        }

        fn command_catalog() -> Value {
            let mut commands = serde_json::Map::new();
            $(
                #[allow(unused_mut)]
                let mut properties = serde_json::Map::new();
                #[allow(unused_mut)]
                let mut required = Vec::<&str>::new();
                $($(
                    describe_field(&mut properties, &mut required, stringify!($field), stringify!($kind));
                )*)?
                let name = command_name(stringify!($variant));
                commands.insert(name, json!({"type":"object","properties":properties,"required":required}));
            )*
            Value::Object(commands)
        }
    };
}

fn command_name(variant: &str) -> String {
    let mut name = String::new();
    for (index, letter) in variant.chars().enumerate() {
        if index > 0 && letter.is_ascii_uppercase() {
            name.push('_');
        }
        name.push(letter.to_ascii_lowercase());
    }
    name
}

fn views_schema() -> Value {
    json!({
        "type":"array","minItems":1,"maxItems":32,
        "items":{"type":"object","additionalProperties":false,
            "required":["name","origin","axes","mm_per_unit","profiles"],
            "properties":{
                "name":{"type":"string"},
                "origin":{"type":"array","minItems":2,"maxItems":2,"items":{"type":"number"}},
                "axes":{"type":"array","minItems":2,"maxItems":2,
                    "items":{"enum":["X","Y","Z","-X","-Y","-Z"]}},
                "mm_per_unit":{"type":"number","exclusiveMinimum":0},
                "profiles":{"type":"object","additionalProperties":{"type":"string"}}
            }}
    })
}

fn coordinates(count: usize) -> Value {
    json!({"type":"array","minItems":count,"maxItems":count,"items":{"type":"number"}})
}

fn describe_field(
    properties: &mut serde_json::Map<String, Value>,
    required: &mut Vec<&'static str>,
    name: &'static str,
    kind: &str,
) {
    let optional = kind.strip_prefix("Option<").and_then(|kind| kind.strip_suffix('>'));
    let schema = match optional.unwrap_or(kind) {
        "String" => json!({"type":"string"}),
        "u32" | "usize" => json!({"type":"integer","minimum":0}),
        "f64" => json!({"type":"number"}),
        "Shape" => json!({"type":"object"}),
        "Vec<RegisteredView>" => views_schema(),
        "Registration" => json!({
            "type":"object","required":["views","tolerance_mm"],"additionalProperties":false,
            "properties":{
                "views":views_schema(),"tolerance_mm":{"type":"number","minimum":0},
                "curve_mm":{"type":"number","exclusiveMinimum":0},
                "features":{"type":"object","additionalProperties":{"type":"object","required":["role"],
                    "properties":{"role":{"type":"string"},"material":{"type":"string"}}}},
                "landmarks":{"type":"object","additionalProperties":{"type":"object","required":["marks"],
                    "properties":{"marks":{"type":"object","additionalProperties":{"type":"string"}},
                    "target_mm":coordinates(3)}}},
                "distances":{"type":"array","items":{"type":"object","required":["from","to","length_mm"],
                    "properties":{"from":{"type":"string"},"to":{"type":"string"},"length_mm":{"type":"number","minimum":0}}}}
            }
        }),
        "GuideCamera" => json!({
            "type":"object","required":["eye_m","target_m","up","focal_px","principal_px"],
            "properties":{"eye_m":coordinates(3),"target_m":coordinates(3),"up":coordinates(3),
                "focal_px":{"type":"number","exclusiveMinimum":0},"principal_px":coordinates(2)}
        }),
        "Vec<Shape>" => json!({"type":"array","items":{"type":"object"}}),
        "Vec<String>" => json!({"type":"array","items":{"type":"string"}}),
        "Paint" => json!({"description":"Hex color string or paint object."}),
        "BooleanOp" => json!({"type":"string"}),
        "Transform" => {
            for field in ["translate", "scale", "pivot"] {
                properties.insert(field.into(), json!({"type":"array","items":{"type":"number"},"minItems":2,"maxItems":2}));
            }
            properties.insert("rotate".into(), json!({"type":"number"}));
            return;
        }
        "LayerChanges" => {
            properties.insert("name".into(), json!({"type":"string"}));
            properties.insert("visible".into(), json!({"type":"boolean"}));
            properties.insert("locked".into(), json!({"type":"boolean"}));
            properties.insert("opacity".into(), json!({"type":"number"}));
            properties.insert("blend_mode".into(), json!({"type":"string"}));
            properties.insert("effects".into(), json!({"type":"array"}));
            return;
        }
        _ => json!({}),
    };
    properties.insert(name.into(), schema);
    if optional.is_none() {
        required.push(name);
    }
}

define_commands! {
    ListViewerSessions,
    ViewerContext { id: Option<String> },
    ListViewerSnapshots,
    ViewerSnapshot { id: String },
    DefineSymbol {
        id: String,
        parts: Vec<Shape>,
    },
    SetSymbolFill {
        symbol: String,
        part: String,
        fill: Paint,
    },
    RemoveSymbol {
        id: String,
    },
    CreateLayer {
        id: String,
        name: String,
    },
    UpdateLayer {
        id: String,
        #[serde(flatten)]
        changes: LayerChanges,
    },
    MoveLayer {
        id: String,
        index: usize,
    },
    RemoveLayer {
        id: String,
    },
    MoveShape {
        id: String,
        layer: Option<String>,
        index: usize,
    },
    Group {
        id: String,
        shapes: Vec<String>,
    },
    Ungroup {
        id: String,
    },
    Duplicate {
        id: String,
        new_id: String,
        layer: Option<String>,
        fill: Option<Paint>,
    },
    Transform {
        id: String,
        #[serde(flatten)]
        change: Transform,
    },
    Clip {
        id: String,
        source: String,
    },
    Unclip {
        id: String,
    },
    SetFill {
        id: String,
        fill: Paint,
    },
    Boolean {
        id: String,
        op: BooleanOp,
        left: String,
        right: String,
        layer: Option<String>,
        fill: Option<Paint>,
    },
    Bounds {
        id: String,
    },
    Contours {
        id: String,
        tolerance: Option<f64>,
    },
    SetRegistration {
        registration: Registration,
    },
    ClearRegistration,
    QueryRegistration,
    RegisteredContours {
        views: Option<Vec<RegisteredView>>,
        tolerance_mm: Option<f64>,
        curve_mm: Option<f64>,
        camera: Option<GuideCamera>,
    },
    HitTest {
        x: f64,
        y: f64,
    },
    Inspect,
    Resize {
        width: u32,
        height: u32,
    },
    Put {
        shape: Shape,
        layer: Option<String>,
    },
    Remove {
        id: String,
    },
    ExportSvg,
    ExportPng,
    Help {
        topic: Option<String>,
    },
}

mod discovery;
fn main() -> ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--interfaces")) {
        if let Err(error) = discovery::interfaces() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return std::process::ExitCode::SUCCESS;
    }
    if std::env::args_os().skip(1).eq([std::ffi::OsStr::new("--discover")]) {
        if let Err(error) = discovery::discover() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return std::process::ExitCode::SUCCESS;
    }
    if std::env::args_os().skip(1).eq([std::ffi::OsStr::new("--manifest")]) {
        let manifest = serde_json::json!({
            "editor": {"schema":1,"scope":"session","actions":["status","renew","pin","unpin","close_when_idle"],"transport":"editor_lease"},
            "interfaces": {"schema":1,"args":["--interfaces","SESSION"],"root":"cwd"},
            "exchange": {
                "schema": 1,
                "inputs": [],
                "outputs": [{"format":"image/png","command":"export_png","usage":"Use --output artwork.png"},
                    {"format":"atk/registered-contours-v1","command":"registered_contours","usage":"Supply calibrated views or a saved registration. Select a closed profile in metres."}]
            },
            "discovery": {"schema":1,"args":["--discover"],"root":"cwd"},
            "schema": 1,
            "id": "vector",
            "version": env!("CARGO_PKG_VERSION"),
            "capabilities": ["drawing.create", "drawing.export", "geometry.contours"],
            "produces": ["image/png", "image/svg", "atk/contours"],
            "consumes": ["application/json"],
            "usage": "atk-vector-cli --session sky --file recipes/art.json. Export separately with --session sky --command '{\"command\":\"export_png\"}' --output assets/sky.png."
        });
        println!("{manifest}");
        return ExitCode::SUCCESS;
    }

    let mut arguments = env::args_os().skip(1);
    let flag = arguments.next();
    let version = flag.is_some_and(|flag| flag == "--version" || flag == "-V") && arguments.next().is_none();
    if version {
        return match build_identity::print_version() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                println!("{}", json!({"ok":false,"error":error.to_string()}));
                ExitCode::FAILURE
            }
        };
    }

    let mcp_mode = env::args().any(|argument| argument == "--mcp");
    match run() {
        Ok(reply) => {
            if env::args().any(|argument| argument == "--commands") {
                println!("{reply}");
            } else if !mcp_mode {
                println!("{}", json!({"ok":true,"result":reply}));
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let reply = json!({"ok":false,"error":error.to_string()});
            if mcp_mode {
                eprintln!("{reply}");
            } else {
                println!("{reply}");
            }
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<Value> {
    let mut project = PathBuf::from(".");
    let mut session = String::from("default");
    let mut input = None;
    let mut output = None;
    let mut mcp_mode = false;
    let mut editor_host = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--mcp" {
            mcp_mode = true;
            continue;
        }
        if arg == "--editor-job-host" {
            editor_host = true;
            continue;
        }
        if arg == "--commands" {
            return Ok(json!({"tools":mcp_catalog()}));
        }
        if arg == "--help" || arg == "-h" {
            return Ok(json!(
                "atk-vector-cli [--project DIR] [--session ID] [--file FILE | --command JSON] [--output FILE]; accepts JSON commands or arrays via stdin. Use batch_submit, batch_status, and editor_lease for reconnectable session jobs. Use --mcp for stdio MCP or --commands for machine-readable help. Use --version or -V for build identity."
            ));
        }
        let value = args.next().ok_or("Missing option value")?;
        match arg.as_str() {
            "--project" => project = value.into(),
            "--session" => session = value,
            "--command" if input.is_none() => input = Some(value),
            "--output" | "-o" if output.is_none() => output = Some(PathBuf::from(value)),
            "--file" if input.is_none() => input = Some(fs::read_to_string(value)?),
            _ => return Err(format!("Unknown or repeated option {arg}").into()),
        }
    }
    if editor_host {
        let directory = session_dir(&project, &session)?;
        editor_jobs::serve(&directory, move |request| execute_job(&project, &session, request))?;
        return Ok(Value::Null);
    }

    if mcp_mode {
        project = fs::canonicalize(&project)?;
        env::set_current_dir(&project)?;
        let catalog = mcp_catalog();
        mcp::serve("atk-vector", &catalog, true, |name, arguments| {
            if name == "batch" {
                mcp::batch_commands(arguments)?;
            }
            let output = export_path(name, arguments)?;
            dispatch(&project, &session, name, arguments, output)
                .map(|reply| json!({"ok":true,"result":reply}))
        })?;
        return Ok(Value::Null);
    }
    let source = match input {
        Some(s) => s,
        None => {
            let mut s = String::new();
            io::stdin().read_to_string(&mut s)?;
            s
        }
    };
    let request: Value = serde_json::from_str(source.trim_start_matches('\u{feff}'))?;
    Ok(mcp::call_local(request, "batch", |name, arguments| {
        dispatch(&project, &session, name, arguments, output)
    })?)
}

fn dispatch(project: &Path, session: &str, name: &str, arguments: &Value, output: Option<PathBuf>) -> std::result::Result<Value, String> {
    if !editor_jobs::is_control(name) {
        return mcp_execute(project, session, name, arguments, output, &mut None);
    }
    if output.is_some() {
        return Err("--output requires a single export command".into());
    }

    let project = std::path::absolute(project).map_err(|error| error.to_string())?;
    let directory = session_dir(&project, session).map_err(|error| error.to_string())?;
    let launch_args = [OsString::from("--project"), project.into_os_string(), "--session".into(), session.into()];
    let request = mcp::native_command(name, arguments)?;
    let mut reply = editor_jobs::route(&directory, &launch_args, &request)?;
    Ok(reply["result"].take())
}

fn execute_job(project: &Path, session: &str, request: Value) -> Value {
    let mut saved_revision = None;
    let outcome = mcp::call_local(request, "batch", |name, arguments| {
        let output = export_path(name, arguments)?.map(|path| project.join(path));
        mcp_execute(project, session, name, arguments, output, &mut saved_revision)
    });
    match outcome {
        Ok(reply) => {
            let mut receipt = json!({"ok":true,"result":reply});
            if let Some(revision) = saved_revision {
                receipt["saved_revision"] = json!(revision);
            }
            receipt
        }
        Err(error) => json!({"ok":false,"error":error}),
    }
}

fn export_path(name: &str, arguments: &Value) -> std::result::Result<Option<PathBuf>, String> {
    match arguments.get("output_path") {
        Some(path) if matches!(name, "export_png" | "export_svg") => {
            Ok(Some(PathBuf::from(path.as_str().ok_or("output_path must be a string")?)))
        }
        _ => Ok(None),
    }
}

fn mcp_execute(
    project: &std::path::Path,
    session: &str,
    name: &str,
    arguments: &Value,
    output: Option<PathBuf>,
    saved_revision: &mut Option<u64>,
) -> std::result::Result<Value, String> {
    let request = if name == "batch" {
        arguments.get("commands").filter(|value| value.is_array()).cloned().ok_or("Expected commands array")?
    } else {
        mcp::native_command(name, arguments)?
    };
    execute_request(project, session, request, output, saved_revision).map_err(|error| error.to_string())
}

fn mcp_catalog() -> Vec<Value> {
    let definitions = command_catalog();
    let mut tools: Vec<_> = definitions.as_object().unwrap().iter().map(|(name, schema)| {
        let mut schema = schema.clone();
        if matches!(name.as_str(), "export_svg" | "export_png") {
            schema["additionalProperties"] = json!(false);
            schema["properties"]["output_path"] = json!({"type":"string"});
            if name == "export_png" {
                schema["required"] = json!(["output_path"]);
            }
        }
        let mut tool = mcp::tool(name, schema);
        if name == "help" {
            tool["description"] = json!("Read topic workflow for authoring, command-api for schemas or registered_contours for measured geometry.");
        }
        tool
    }).collect();
    tools.push(mcp::batch_tool("batch"));
    tools.extend(editor_jobs::tools());
    tools
}

fn validate_export_fields(request: &Value) -> Result<()> {
    let Some(arguments) = request.as_object() else {
        return Ok(());
    };
    let Some(command @ ("export_svg" | "export_png")) = arguments.get("command").and_then(Value::as_str) else {
        return Ok(());
    };

    let unsupported = arguments.keys().find(|field| !matches!(field.as_str(), "command" | "output_path"));
    if let Some(field) = unsupported {
        return Err(format!("{command} exports the whole artboard and does not accept {field:?}").into());
    }

    Ok(())
}

fn execute_request(project: &Path, session: &str, request: Value, output: Option<PathBuf>, saved_revision: &mut Option<u64>) -> Result<Value> {
    let requests = request.as_array().map_or(std::slice::from_ref(&request), Vec::as_slice);
    for request in requests {
        validate_export_fields(request)?;
    }

    let batch = request.is_array();
    let commands: Vec<Command> = if batch {
        serde_json::from_value(request)?
    } else {
        vec![serde_json::from_value(request)?]
    };
    if output.is_some()
        && (batch
            || !matches!(
                commands.as_slice(),
                [Command::ExportSvg | Command::ExportPng]
            ))
    {
        return Err("--output requires a single export command".into());
    }
    if commands
        .iter()
        .any(|command| matches!(command, Command::ExportPng))
        && output.is_none()
    {
        return Err("export_png requires --output FILE".into());
    }

    let dir = session_dir(project, session)?;
    let editing = commands.iter().any(|c| {
        !matches!(
            c,
            Command::Help { .. }
                | Command::Inspect
                | Command::ListViewerSessions
                | Command::ViewerContext { .. }
                | Command::ListViewerSnapshots
                | Command::ViewerSnapshot { .. }
                | Command::Bounds { .. }
                | Command::Contours { .. }
                | Command::RegisteredContours { .. }
                | Command::QueryRegistration
                | Command::HitTest { .. }
                | Command::ExportSvg
                | Command::ExportPng
        )
    });
    let _lock = if editing {
        Some(Document::lock_session(&dir)?)
    } else {
        None
    };
    let path = dir.join("document.json");
    let exists = path.try_exists()?;
    let mut doc = if exists {
        Document::load(&dir)?
    } else {
        Document::default()
    };
    let mut replies = Vec::new();
    for command in commands {
        let reply = match command {
            Command::ListViewerSessions => atk_vector::viewer_context::list(project, false)?,
            Command::ListViewerSnapshots => atk_vector::viewer_context::list(project, true)?,
            Command::ViewerContext { id } => atk_vector::viewer_context::get(project, id.as_deref(), false, |id| atk_vector::viewer_context::model_revision(project, id))?,
            Command::ViewerSnapshot { id } => atk_vector::viewer_context::get(project, Some(&id), true, |id| atk_vector::viewer_context::model_revision(project, id))?,

            Command::Help { topic: Some(topic) } if topic == "set_registration" => json!({
                "example":{"command":"set_registration","registration":{"tolerance_mm":1,"views":[
                    {"name":"side","origin":[0,100],"axes":["X","-Z"],"mm_per_unit":5,"profiles":{"wheel":"side-wheel"}},
                    {"name":"top","origin":[0,200],"axes":["X","Y"],"mm_per_unit":5,"profiles":{"wheel":"top-wheel"}}
                ],"features":{"wheel":{"role":"running gear","material":"rubber"}},
                "landmarks":{"axle":{"marks":{"side":"side-hub","top":"top-hub"}}}}},
                "result":"Save the complete registration as document v5. Re-evaluate live geometry with registered_contours without views. query_registration reads the recipe even when shapes go missing. clear_registration removes metadata."
            }),
            Command::Help { topic: Some(topic) } if topic == "registered_contours" => json!({
                "example":{"command":"registered_contours","tolerance_mm":1,"views":[
                    {"name":"side","origin":[0,100],"axes":["X","-Z"],"mm_per_unit":5,"profiles":{"wheel":"side-wheel"}},
                    {"name":"top","origin":[0,200],"axes":["X","Y"],"mm_per_unit":5,"profiles":{"wheel":"top-wheel"}}
                ]},
                "result":"Metre profiles ordered for atk-mesh extrude_polygon. Supply the missing plane position and depth. Axes describe artboard right and down. Shared feature names compare min/max bounds on common axes. consistent is null when nothing overlaps. curve_mm defaults to 0.25."
            }),
            Command::Help { topic: Some(topic) } if topic == "contours" => json!({
                "example":{"command":"contours","id":"emblem","tolerance":0.05},
                "result":"Transformed geometry by shape and symbol part in artboard units (X right, Y down). Open lines and nonzero-fill closed boundaries are separate. Paint and clips are excluded.",
                "mesh":"For a simple closed outer ring, scale its points to model units, map the axes, and pass them to atk-mesh extrude_polygon."
            }),
            Command::Help { topic: Some(topic) } if topic == "workflow" => {
                json!({"topic":topic,"text":include_str!("../docs/workflow.md")})
            }
            Command::Help { topic: Some(topic) } if topic == "command-api" => command_catalog(),
            Command::Help { .. } => json!(command_names()),
            Command::DefineSymbol { id, parts } => {
                doc.define_symbol(id.clone(), parts)?;
                json!({"id":id})
            }
            Command::SetSymbolFill { symbol, part, fill } => {
                doc.set_symbol_fill(&symbol, &part, fill)?;
                json!({"symbol":symbol,"part":part})
            }
            Command::RemoveSymbol { id } => {
                doc.remove_symbol(&id)?;
                json!({"id":id})
            }
            Command::Group { id, shapes } => {
                doc.group(&id, &shapes)?;
                json!({"id":id})
            }
            Command::Ungroup { id } => {
                doc.ungroup(&id)?;
                json!({"id":id})
            }
            Command::Duplicate {
                id,
                new_id,
                layer,
                fill,
            } => {
                let members = doc.duplicate(&id, &new_id, layer.as_deref())?;
                if let Some(paint) = fill {
                    doc.set_fill(&new_id, paint)?;
                }
                json!({"id":new_id,"shapes":members})
            }
            Command::Transform { id, change } => {
                doc.transform(&id, change)?;
                json!({"id":id})
            }
            Command::Clip { id, source } => {
                doc.clip(&id, Some(source))?;
                json!({"id":id})
            }
            Command::Unclip { id } => {
                doc.clip(&id, None)?;
                json!({"id":id})
            }
            Command::SetFill { id, fill } => {
                doc.set_fill(&id, fill)?;
                json!({"id":id})
            }
            Command::Boolean {
                id,
                op,
                left,
                right,
                layer,
                fill,
            } => {
                doc.boolean(
                    id.clone(),
                    op,
                    &left,
                    &right,
                    layer.as_deref(),
                    fill.unwrap_or_else(|| "#3546a0".into()),
                )?;
                doc.validate()?;
                json!({"id":id})
            }
            Command::Bounds { id } => doc.bounds(&id)?,
            Command::SetRegistration { registration } => {
                let report = registration.evaluate(&doc, None)?;
                doc.registration = Some(registration);
                doc.version = 5;
                json!({"consistent":report["consistent"],"checks":report["checks"],"constraints":report["constraints"]})
            }
            Command::ClearRegistration => {
                json!({"removed":doc.registration.take().is_some()})
            }
            Command::QueryRegistration => serde_json::to_value(&doc.registration)?,
            Command::RegisteredContours { views: Some(views), tolerance_mm, curve_mm, camera } => {
                if camera.is_some() {
                    return Err("Guide cameras require a saved registration. Omit views.".into());
                }
                let tolerance = tolerance_mm.ok_or("Supply tolerance_mm for explicit views")?;
                doc.registered_contours(&views, tolerance, curve_mm.unwrap_or(0.25))?
            }
            Command::RegisteredContours { views: None, tolerance_mm, curve_mm, camera } => {
                if tolerance_mm.is_some() || curve_mm.is_some() {
                    return Err("Set tolerances on the registration or supply explicit views".into());
                }
                let registration = doc.registration.as_ref().ok_or("No registration saved")?;
                registration.evaluate(&doc, camera)?
            }
            Command::Contours { id, tolerance } => doc.contours(&id, tolerance)?,
            Command::HitTest { x, y } => doc.hit_test(x, y)?,
            Command::Inspect => serde_json::to_value(&doc)?,
            Command::ExportSvg | Command::ExportPng => {
                if let Some(path) = &output {
                    let bytes = match command {
                        Command::ExportPng => raster::png(&doc)?,
                        _ => doc.svg().into_bytes(),
                    };
                    fs::write(path, &bytes)?;
                    json!({"path":path, "bytes":bytes.len()})
                } else {
                    json!(doc.svg())
                }
            }
            Command::Resize { width, height } => {
                doc.width = width;
                doc.height = height;
                doc.validate()?;
                json!({"width":width,"height":height})
            }
            Command::Put { shape, layer } => {
                let reply = json!({"id":shape.id});
                doc.put(shape, layer.as_deref())?;
                doc.validate()?;
                reply
            }
            Command::Remove { id } => {
                doc.remove_shape(&id)?;
                json!({"id":id})
            }
            Command::CreateLayer { id, name } => {
                let reply = json!({"id":id});
                doc.layers.push(Layer::new(id, name));
                doc.validate()?;
                reply
            }
            Command::UpdateLayer { id, changes } => {
                let i = doc.layer_index(&id)?;
                doc.layers[i].update(changes)?;
                doc.validate()?;
                json!({"id":id})
            }
            Command::MoveLayer { id, index } => {
                doc.move_layer(&id, index)?;
                json!({"id":id})
            }
            Command::RemoveLayer { id } => {
                doc.remove_layer(&id)?;
                json!({"id":id})
            }
            Command::MoveShape { id, layer, index } => {
                doc.move_shape(&id, layer.as_deref(), index)?;
                json!({"id":id})
            }
        };
        if editing
            && doc.version == 2
            && doc.layers.iter().flat_map(|l| &l.shapes).any(|s| {
                s.group.is_some()
                    || s.clip.is_some()
                    || !s.transform.identity()
                    || matches!(s.fill, Paint::Gradient(_))
                    || matches!(s.stroke, Paint::Gradient(_))
            })
        {
            doc.version = 3;
        }
        replies.push(reply);
    }
    if editing {
        doc.save(&dir)?;
    }
    if editing || exists {
        *saved_revision = Some(doc.revision);
    }

    Ok(if batch {
        json!(replies)
    } else {
        replies.remove(0)
    })
}
