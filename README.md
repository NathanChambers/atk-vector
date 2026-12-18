# atk-vector

Read the [authoring workflow](docs/workflow.md) or request `{"command":"help","topic":"workflow"}` in the tool.

Author vector drawings with a JSON CLI and review the saved artboard in a local browser viewer. Each project can hold multiple named drawing sessions.

## What you can do

- Create vector artwork with editable shapes, layers, and shared symbols.
- Review drawings in a local browser and query precise geometry for other tools.
- Export whole artboards as SVG or transparent PNG.

## Install

Install a stable Rust toolchain. From the atk-vector source checkout, run:

```sh
cargo install --path . --locked
```

Cargo installs `atk-vector-cli` for your agent and `atk-vector` for the browser viewer. Both go in Cargo's bin directory, usually `~/.cargo/bin`.

## Use with an agent

Add the [`atk-vector` skill](.agents/skills/atk-vector/SKILL.md) using your agent's skill installation instructions. Open the agent in your project directory and give it a task.

> Draw a simple sun icon on its own layer and export the artboard as SVG.

## Open the viewer

Run `atk-vector` from your project directory and open the printed URL. Choose a saved drawing or pass `--session ID` to open one directly. Drag to pan, scroll to zoom, and press `F` to fit the artboard.

The viewer listens on loopback by default. To open the read-only viewer on another device on a trusted local network, run `atk-vector --lan` and use `http://<host-LAN-IP>:<port>` on the other device. Use the host’s IPv4 address and the port printed at startup.

## Create a drawing from the CLI

Run these commands in your project directory. Pass `--project DIR` to use a different directory.

```sh
echo '{"command":"put","shape":{"id":"sun","type":"ellipse","cx":80,"cy":80,"rx":36,"ry":36,"fill":"#ffb84d"}}' | atk-vector-cli --session drawing
atk-vector --session drawing
```

## Authoring

Pass a JSON command or array through stdin, `--command JSON`, or `--file FILE`. Replies are JSON objects with `ok` and either `result` or `error`. A failed command exits with a nonzero status. A batch saves its edits together after every command succeeds.

For a long operation, send `batch_submit` through the CLI or MCP with a stable `id` and a `commands` array. The session's editor runs the job after the client disconnects. Repeat the same ID and commands if the acknowledgement is lost, then poll `batch_status` with that ID. Add `"reply":1` to retrieve the first command's saved reply. Background jobs stop on the first failed command and preserve earlier successful commands. For a background PNG or SVG export, put `output_path` on the export command. Relative paths resolve from the project.

Use `editor_lease` with the action `status`, `renew`, `pin`, `unpin`, or `close_when_idle` to control the session's editor lifetime.

| Command | Fields and behavior |
| --- | --- |
| `resize` | Set positive integer artboard `width` and `height`. Shape coordinates stay fixed. |
| `put` | Supply a complete `shape`. A new ID draws on top of the specified `layer` (default `artwork`). Reusing an ID replaces that shape in place. |
| `remove` | Delete the shape with the supplied `id`. |
| `create_layer` | Add a topmost layer with a unique `id` and a display `name`. |
| `update_layer` | Set any of `name`, `visible`, `locked`, `opacity` (0–1), `blend_mode` (normal, multiply, screen), or `effects` for an `id`. |
| `move_layer` | Move layer `id` to its final zero-based `index`, counted from the back. |
| `move_shape` | Move shape `id` to its final `index` within its current layer or a destination `layer`. |
| `remove_layer` | Remove an empty layer by `id`. The default `artwork` layer is permanent. |
| `inspect` | Return the versioned document, including shapes in paint order. |
| `export_svg` | Return SVG markup, or write an SVG file with `--output FILE`. |
| `export_png` | Write a transparent PNG at the artboard dimensions with `--output FILE`. |
| `help` | List command names. |

SVG and PNG exports always use the whole artboard. Export commands reject unsupported fields such as a shape ID or region.

For file exports, send a single command such as `{"command":"export_png"}` to `atk-vector-cli --session drawing --output drawing.png`. Relative output paths use the current working directory. Windows uses Direct2D for PNG rendering. On macOS and Linux, install librsvg and make `rsvg-convert` available on PATH.

A shape has an `id`, a `type`, and geometry in artboard units. Use `rect` with `x, y, width, height`, `ellipse` with `cx, cy, rx, ry`, or `path` with SVG path data in `d`. Optional `fill` and `stroke` take three- or six-digit hex colors or `none`. The defaults are a blue fill, no stroke, and a `stroke_width` of one unit.

## Editing silhouettes and shading

To cast a shadow from one shape onto another, duplicate the first shape, offset it in artboard units, and clip it to the receiving shape. The clip follows later edits to its source. Use `move_shape` to place the shadow below the original in the stacking order.

```json
[
  {"command":"duplicate","id":"west-forewing","new_id":"wing-shadow","fill":"#312237"},
  {"command":"transform","id":"wing-shadow","translate":[4,7]},
  {"command":"clip","id":"wing-shadow","source":"west-hind-teal"},
  {"command":"bounds","id":"wing-shadow"}
]
```

- Use `group` with an `id` and a `shapes` array to name a selection on one layer. Grouping preserves draw order. Duplicate, transform, or recolor the group by ID. Duplicating a group names its children `new_id/original_id` and redirects internal clips to the copies. Use `ungroup` to release the members.
- A transform applies `scale:[sx,sy]`, then `rotate` in degrees around `pivot:[x,y]` (default origin), then `translate:[dx,dy]`. A negative scale mirrors the selection.
- A clip uses the source's filled outline, including its transform, regardless of its paint or layer visibility. The source retains its own appearance. Use `unclip` on the target to detach it.
- Use `boolean` with a fresh `id`, `left` and `right` shape IDs, and an `op` of `union`, `intersect`, or `subtract`. Subtraction cuts the right outline from the left. The result is an independent path, and both operands stay editable. Curves are flattened for boolean and spatial calculations with a target tolerance of 0.05 artboard units.
- Use `set_fill` with an `id` and a `fill`. Both fill and stroke also accept gradients on a shape. A linear fill can be `{"type":"linear","from":[0,0],"to":[24,0],"stops":[{"offset":0,"color":"#312237"},{"offset":1,"color":"#312237","opacity":0}]}`. A radial gradient uses `"type":"radial"`, `center:[x,y]`, and a positive `radius` with the same stops. Coordinates are local to the shape.
- `bounds` returns the clipped fill-and-stroke extent for a shape or group, or null for empty geometry. `hit_test` takes artboard `x` and `y` and returns shapes front to back on visible, nonzero-opacity layers. Both queries use geometry and exclude layer effects. A transparent gradient stop still participates in picking.

## Querying geometry for other ATK tools

For mesh profiles, query `{"command":"contours","id":"emblem","tolerance":0.05}` with a shape or group ID. Each entry identifies its shape and optional symbol part, with ordered point pairs in artboard units (X right, Y down). Transforms are applied. Closed subpaths within each primitive resolve to nonzero-fill boundaries, with `hole:true` on inner boundaries. Open subpaths retain their direction. Geometry excludes paint, stroke width, clips, and layer effects. Curve tolerance defaults to 0.05 artboard units; closed boundaries use the geometry engine's four-decimal precision. To extrude a simple closed outer contour in atk-mesh, scale its points into mesh units, flip Y for a Y-up plane, and pass them to `extrude_polygon`.

### Registered orthographic profiles

Use `registered_contours` through CLI or MCP when multiple orthographic views share one artboard. Keep the registration request beside your drawing. Give each view an artboard origin at model zero, the signed model axes that point right and down on the sheet, and its scale in millimetres per artboard unit. The `profiles` keys identify corresponding features across views. Their values select existing shape or group IDs. Use different keys for outlines that represent different extents.

For each matching feature pair, `checks` compares lower and upper bounds on each shared axis. `delta_mm` gives the signed change from the first view to the second. Differences above `tolerance_mm` return `consistent:false` in a successful query. No comparisons return `consistent:null`. Single-view features have no check. Check the named pairs you expect. These tests can detect shifted axle centres and mismatched spans, but cannot recover hidden depth, verify a perspective drawing, or establish surface fit. The optional curve flattening tolerance `curve_mm` defaults to 0.25 mm. Allow for flattening and the four-decimal artboard precision in comparisons.

Each profile has `points` inside its individual contours and a combined `bounds` pair of min/max ranges, all in **metres** in the stated `uv` order. For the missing axis X, Y or Z, the corresponding pairs are YZ, ZX or XY. This matches the native atk-mesh `extrude_polygon` convention. Keep holes and open lines separate. For this single closed hatch outline, an illustrative 40 mm clearance solid starts at Y zero. To try it, send this to your own blank Mesh editor on port 7879.

```powershell
@{
    command = 'extrude_polygon'
    name = 'Hatch clearance'
    points = $opening.contours[0].points
    axis = $opening.axis
    depth = 0.04
} | ConvertTo-Json -Depth 8 -Compress | ../atk-mesh/target/release/atk-mesh-cli.exe --port 7879
```

The wheel shares X, Y and Z extents and the deck shares X. The hatch alone spans X 2.675–3.675 m and Z 1.65–3.65 m. Choose extrusion depth and starting plane independently from a measured third dimension or a documented assumption.

### Save design intent and check landmarks

`set_registration` saves one complete registration in the current editable session. Use it on a working version of a drawing. It upgrades that document to version 5. Keep the read-only `registered_contours` query with explicit views for earlier documents that must stay unchanged. Old files still open. Use the updated tool for documents with a saved registration.

Each `features` key matches a profile name. A feature stores a construction `role` and an optional opaque `material` ID for the consumer to resolve. A landmark references a shape or group in each of at least two views that jointly span XYZ. The tool measures its transformed contour bounds centre, so draw a small independent marker for an off-centre pivot or bolt and transform it with the part. Paint and clipping do not affect these datums.

Every `registered_contours` call without views remeasures the current drawing. Inspect `consistent`, `checks` and `constraints` before using a profile. A valid recipe with inconsistent measurements can still be saved for repair. The spread of all observations on each axis and each observation's deviation from the optional XYZ `target_mm` must stay within `tolerance_mm`. The reported `landmarks_m` are axis-wise means. Distances use those means in 3D. For example, shifting just the second side wheel two artboard units right gives a 10 mm disagreement on X. The two wheelbase measurements change by +5 and −5 mm. To repair a deleted source, restore its ID or read the saved metadata with `query_registration` and pass the revised object as `registration` to `set_registration`. Use `clear_registration` to remove registration metadata while retaining the artwork and v5 file format.

Add a pinhole camera to generate pixel guides for a perspective drawing. For example, the following projects onto a 1280 × 720 sheet with its origin at top left.

```json
{"command":"registered_contours","camera":{"eye_m":[-5,8,5],"target_m":[4,0,1.5],"up":[0,0,1],"focal_px":900,"principal_px":[640,360]}}
```

Use the named `guide.points_px` pairs as reference points for a construction layer. The camera is right-handed with square pixels. Points on or behind the eye plane return null. Coordinates outside the canvas remain unclipped. Projection does not evaluate visibility, generate hidden faces or create artwork.

## Shared symbols

Use `define_symbol` to create or replace an ordered list of primitive shapes in local coordinates. Each part has an ID local to its symbol. Place the symbol using a shape of type `instance` with a `symbol` reference. Instances support transforms, groups, clipping, duplication, bounds and hit testing. Paint belongs to the definition. A shared edit affects every placement, including placements on locked layers. Remove all placements before using `remove_symbol`.

```json
[
  {"command":"define_symbol","id":"cap","parts":[{"id":"face","type":"rect","x":-20,"y":-20,"width":40,"height":40,"fill":"#681332"}]},
  {"command":"put","shape":{"id":"first-cap","type":"instance","symbol":"cap","transform":[1,0,0,1,64,64]}},
  {"command":"set_symbol_fill","symbol":"cap","part":"face","fill":"#240f1c"}
]
```

Use `inspect` to retrieve the definition before editing geometry or changing the part order with `define_symbol`. Symbol documents use format version 4.

## Layer appearance

Open **Layers** in the viewer to inspect the drawing from front to back. Check or uncheck any layer to show or hide it in the current preview. Reload the page to restore the saved visibility. Use `update_layer` through the CLI or MCP to save a visibility change for SVG and PNG exports.

Layers and their shapes are stored back to front. Shape IDs are unique throughout the drawing. Hiding a layer excludes it from the rendered artboard. Locking protects its contents, order, and properties until an update sets `locked` to false.

Effects apply to the combined layer in array order. A blur radius is the Gaussian standard deviation in artboard units (0–250). A drop shadow uses the same radius, signed offsets, and a six-digit hex color. After effects, the renderer applies layer opacity and blends the result with the layers below. Set `effects` to an empty array to clear the stack.

This batch moves the sun from the quickstart onto a new layer and gives it a shadow.

```json
[
  {"command":"create_layer","id":"light","name":"Light"},
  {"command":"move_shape","id":"sun","layer":"light","index":0},
  {"command":"update_layer","id":"light","opacity":0.8,"blend_mode":"screen","effects":[{"type":"blur","radius":1},{"type":"drop_shadow","dx":4,"dy":6,"radius":3,"color":"#604030"}]}
]
```

Version 1 drawings open with their shapes in a single layer named Artwork. Reading or exporting leaves the original file intact. The next successful edit saves the layered version.

The first edit creates `.vector/sessions/<id>/document.json`. New drawings start at 800 × 600 with a transparent background. The viewer displays transparency on white.

## License

[MIT](LICENSE)

## Viewer snapshots

Open **Snapshots** to save the current view. Leave the name blank for a short default. Use **Copy reference** to paste an exact snapshot ID into an agent request, **Restore** to return to a saved view, or **Delete** to remove the snapshot.

Vector captures include the current artboard, pan and zoom, preview layer visibility, and selected shapes. Click a shape to select it. Use Ctrl or Command to extend the selection.

The CLI and MCP expose `list_viewer_sessions`, `viewer_context`, `list_viewer_snapshots`, and `viewer_snapshot`. Pass the copied ID as `id` to `viewer_snapshot`. Snapshots live in a separate viewer metadata directory and preserve the authored model. A snapshot reports whether its model revision has changed.
