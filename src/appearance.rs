use atk_vector::{BlendMode, Effect, Layer, Result};
use windows::Win32::Graphics::Direct2D::*;
use windows::core::GUID;

fn effect(
    context: &ID2D1DeviceContext5,
    kind: &GUID,
    inputs: &[&ID2D1Image],
) -> Result<ID2D1Effect> {
    unsafe {
        let effect = context.CreateEffect(kind)?;
        for (index, image) in inputs.iter().enumerate() {
            effect.SetInput(index as u32, *image, true);
        }
        Ok(effect)
    }
}

pub fn apply(
    context: &ID2D1DeviceContext5,
    layer: &Layer,
    mut image: ID2D1Image,
    backdrop: &ID2D1Bitmap1,
) -> Result<ID2D1Image> {
    use windows::core::Interface;
    unsafe {
        let size = backdrop.GetPixelSize();
        let bounds = [0.0, 0.0, size.width as f32, size.height as f32];
        let crop = |image: &ID2D1Image| -> Result<ID2D1Image> {
            let crop = effect(context, &CLSID_D2D1Crop, &[image])?;
            crop.SetValue(
                0,
                D2D1_PROPERTY_TYPE_VECTOR4,
                &bounds.map(f32::to_ne_bytes).concat(),
            )?;
            Ok(crop.GetOutput()?)
        };
        for appearance in &layer.effects {
            image = match appearance {
                Effect::Blur { radius } => {
                    let blur = effect(context, &CLSID_D2D1GaussianBlur, &[&image])?;
                    blur.SetValue(0, D2D1_PROPERTY_TYPE_FLOAT, &radius.to_ne_bytes())?;
                    blur.GetOutput()?
                }
                Effect::DropShadow {
                    radius,
                    dx,
                    dy,
                    color,
                } => {
                    let shadow = effect(context, &CLSID_D2D1Shadow, &[&image])?;
                    shadow.SetValue(0, D2D1_PROPERTY_TYPE_FLOAT, &radius.to_ne_bytes())?;
                    let rgb = u32::from_str_radix(&color[1..], 16)?;
                    let rgba = [
                        ((rgb >> 16) & 255) as f32 / 255.0,
                        ((rgb >> 8) & 255) as f32 / 255.0,
                        (rgb & 255) as f32 / 255.0,
                        1.0,
                    ];
                    shadow.SetValue(
                        1,
                        D2D1_PROPERTY_TYPE_VECTOR4,
                        &rgba.map(f32::to_ne_bytes).concat(),
                    )?;
                    let offset = effect(
                        context,
                        &CLSID_D2D12DAffineTransform,
                        &[&crop(&shadow.GetOutput()?)?],
                    )?;
                    let matrix = [1.0, 0.0, 0.0, 1.0, *dx, *dy];
                    offset.SetValue(
                        2,
                        D2D1_PROPERTY_TYPE_MATRIX_3X2,
                        &matrix.map(f32::to_ne_bytes).concat(),
                    )?;
                    effect(
                        context,
                        &CLSID_D2D1Composite,
                        &[&offset.GetOutput()?, &image],
                    )?
                    .GetOutput()?
                }
            };
            image = crop(&image)?;
        }
        if layer.opacity != 1.0 {
            let opacity = effect(context, &CLSID_D2D1Opacity, &[&image])?;
            opacity.SetValue(0, D2D1_PROPERTY_TYPE_FLOAT, &layer.opacity.to_ne_bytes())?;
            image = opacity.GetOutput()?;
        }
        let background = backdrop.cast()?;
        let inputs = [&background, &image];
        let merged = match layer.blend_mode {
            BlendMode::Normal => effect(context, &CLSID_D2D1Composite, &inputs)?,
            mode => {
                use Common::{D2D1_BLEND_MODE_MULTIPLY, D2D1_BLEND_MODE_SCREEN};
                let blend = effect(context, &CLSID_D2D1Blend, &inputs)?;
                let value = match mode {
                    BlendMode::Screen => D2D1_BLEND_MODE_SCREEN,
                    _ => D2D1_BLEND_MODE_MULTIPLY,
                };
                blend.SetValue(0, D2D1_PROPERTY_TYPE_ENUM, &value.0.to_ne_bytes())?;
                blend
            }
        };
        Ok(merged.GetOutput()?)
    }
}
