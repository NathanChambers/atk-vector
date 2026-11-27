#[cfg(windows)]
#[path = "appearance.rs"]
mod appearance;
use atk_vector::{Document, Result};

pub fn png(document: &Document) -> Result<Vec<u8>> {
    if u64::from(document.width) * u64::from(document.height) > 64 * 1024 * 1024 {
        return Err("PNG artboards must fit within 64 megapixels".into());
    }
    render(document)
}

#[cfg(windows)]
fn render(document: &Document) -> Result<Vec<u8>> {
    use windows::{
        Win32::{
            Graphics::{
                Direct2D::{Common::*, *},
                Direct3D::D3D_DRIVER_TYPE_WARP,
                Direct3D11::*,
                Dxgi::{Common::DXGI_FORMAT_R8G8B8A8_UNORM, IDXGIDevice},
            },
            UI::Shell::SHCreateMemStream,
        },
        core::Interface,
    };

    let size = D2D_SIZE_U {
        width: document.width,
        height: document.height,
    };
    let viewport = D2D_SIZE_F {
        width: size.width as f32,
        height: size.height as f32,
    };
    let mut pixels = Vec::with_capacity(size.width as usize * size.height as usize * 4);
    unsafe {
        let mut device = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let dxgi: IDXGIDevice = device
            .ok_or("Could not initialize software rendering")?
            .cast()?;
        let renderer = D2D1CreateDevice(&dxgi, None)?;
        let context: ID2D1DeviceContext5 = renderer
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?
            .cast()?;
        let mut properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_R8G8B8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            ..Default::default()
        };
        let target = context.CreateBitmap(size, None, 0, &properties)?;
        context.SetTarget(&target);
        context.BeginDraw();
        context.Clear(None);
        context.EndDraw(None, None)?;

        let mut backdrop = target;
        for (layer_index, layer) in document
            .layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| layer.visible && layer.opacity > 0.0)
        {
            let mut svg = document.svg_header();
            document.write_shapes(layer_index, &mut svg);
            svg.push_str("</svg>");
            let stream =
                SHCreateMemStream(Some(svg.as_bytes())).ok_or("Could not open SVG stream")?;
            let drawing = context.CreateSvgDocument(&stream, viewport)?;
            let surface = context.CreateBitmap(size, None, 0, &properties)?;
            context.SetTarget(&surface);
            context.BeginDraw();
            context.Clear(None);
            context.DrawSvgDocument(&drawing);
            context.EndDraw(None, None)?;
            let image = appearance::apply(&context, layer, surface.cast()?, &backdrop)?;
            let next = context.CreateBitmap(size, None, 0, &properties)?;
            context.SetTarget(&next);
            context.BeginDraw();
            context.Clear(None);
            context.DrawImage(
                &image,
                None,
                None,
                D2D1_INTERPOLATION_MODE_LINEAR,
                D2D1_COMPOSITE_MODE_SOURCE_OVER,
            );
            context.EndDraw(None, None)?;
            backdrop = next;
        }
        properties.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let copy = context.CreateBitmap(size, None, 0, &properties)?;
        copy.CopyFromBitmap(None, &backdrop, None)?;
        let mapped = copy.Map(D2D1_MAP_OPTIONS_READ)?;
        for y in 0..size.height as usize {
            // Direct2D pads rows. Only copy image bytes while the bitmap is mapped.
            let row = mapped.bits.add(y * mapped.pitch as usize);
            pixels.extend_from_slice(std::slice::from_raw_parts(row, size.width as usize * 4));
        }
        copy.Unmap()?;
    }

    // PNG uses straight alpha, including on antialiased edges.
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = u32::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, size.width, size.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(bytes)
}

#[cfg(not(windows))]
fn render(document: &Document) -> Result<Vec<u8>> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    let mut child = Command::new("rsvg-convert")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start rsvg-convert for PNG export: {error}"))?;
    let input = child
        .stdin
        .take()
        .ok_or("Missing renderer stdin")?
        .write_all(document.svg().as_bytes());
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(format!(
            "PNG rendering failed: {}",
            String::from_utf8_lossy(&output.stderr)
        )
        .into());
    }
    input?;
    Ok(output.stdout)
}
