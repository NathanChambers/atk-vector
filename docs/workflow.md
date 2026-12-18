# Vector workflow

For existing art, use `inspect` to identify the relevant shapes. Query `bounds` for proportions or `contours` for geometry. Check the mark at its intended size.

## Edit and review

1. For new art, establish the artboard size and target viewing scale. For existing art, read inspected layers in back-to-front order.
2. Set artboard dimensions with `resize`. Use `put` with a complete shape to add or replace it by ID. Use `remove` with an ID to delete it. Group related edits with MCP `batch` or a CLI JSON array. Split batches when a later command depends on a returned result. Check the reply's `ok` field.
3. To write an artifact, use `export_svg` or `export_png` with MCP `output_path` or CLI `--output FILE`. PNG preserves artboard size and transparency. Omit the output path on `export_svg` to receive markup in the JSON result. Run `atk-vector --project DIR --session ID` for a live preview.

Use rectangles for boxes, ellipses for circles and ovals, and SVG paths for lines, polygons and Bézier curves. A replacement keeps the original paint order. See the project README for geometry and paint fields.

Use `create_layer` with `id` and `name`, then pass the layer ID as `layer` on new `put` commands. Use `move_shape` with `id`, final zero-based `index`, and optional destination `layer`. Use `move_layer` to reorder a whole layer. Patch appearance with `update_layer`, for example `{"command":"update_layer","id":"shadows","opacity":0.4,"blend_mode":"multiply","effects":[{"type":"blur","radius":3}]}`. The README documents shadow parameters, visibility, and locks.

For layered shading, use `duplicate` with `id`, `new_id`, and optional `fill`, then `transform` the copy and `clip` it to a source shape. Use `set_fill` to adjust a solid or gradient without replacing the geometry. Query `bounds` by ID and `hit_test` by artboard coordinates to check placement. Use `group` for reusable selections and `boolean` for permanent cuts. See the README's editing section for command fields and an example batch.

## Reuse measured geometry

For downstream modeling, query `{"command":"contours","id":"emblem","tolerance":0.05}`. To extrude a single closed outer ring, map its artboard points into model units and pass them as `points` to atk-mesh's `extrude_polygon`.

For measured orthographic drawings on one sheet, use `registered_contours` with per-view `origin`, `axes`, `mm_per_unit` and corresponding `profiles`. Read `help` with topic `registered_contours` for an example. Check the expected shared-axis comparisons before using metre coordinates in Mesh. Missing comparisons report null. Supply depth and starting plane separately.

To retain a registration on an editable drawing, use `set_registration` (document v5) with optional feature roles, material IDs, shared landmark marks, targets and distances. Use `query_registration` to read it and `registered_contours` without views to remeasure live geometry. Inspect constraints and consistency. Supply a camera to project perspective guide points.

## Resume a long operation

For long work, submit native commands through `batch_submit` with a stable `id`. If the client times out, use `batch_status` before retrying with the same ID and commands. Use its one-based `reply` field to retrieve a command receipt. A background job preserves earlier successful commands if a later command fails. Include `output_path` on a background export command. If the job reports `interrupted`, check the saved drawing and receipts before deciding what to submit next.
