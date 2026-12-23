//! The backdrop of a glass pane: what lies behind it, lightly blurred.
//!
//! `Compositor` takes effects as a graph of `IGraphicsEffect` objects that name
//! built-in Direct2D effects. `dwm.exe` runs the graph, and only when something
//! behind the glass changed, so it costs this process nothing.
//!
//! The source is `CreateBackdropBrush`. Below a pane its window is empty, so the
//! brush delivers the windows further down, in full sharpness. The obvious
//! `CreateHostBackdropBrush` cannot make clear glass: DWM hands it out already
//! blurred, with a standard deviation above 20 pixels that no API lowers, and
//! nothing is left of the text behind it.

use std::cell::RefCell;

use windows::core::{h, implement, Interface, Result, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
};
use windows::Win32::Foundation::{E_BOUNDS, E_FAIL, E_INVALIDARG};
use windows::Win32::Graphics::Direct2D::Common::D2D1_BORDER_MODE_HARD;
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED,
};
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING,
};
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectFactoryLoadStatus, CompositionEffectSourceParameter,
    Compositor,
};

use crate::ui::theme;

/// One built-in Direct2D effect with a single input.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    /// In the order of the effect's `D2D1_*_PROP` enumeration.
    properties: Vec<IPropertyValue>,
    source: IGraphicsEffectSource,
    name: RefCell<HSTRING>,
}

impl IGraphicsEffectSource_Impl for Effect_Impl {}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.borrow().clone())
    }

    fn SetName(&self, name: &HSTRING) -> Result<()> {
        self.name.replace(name.clone());
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    /// Only needed for animated properties, of which there are none.
    fn GetNamedPropertyMapping(
        &self,
        _name: &PCWSTR,
        _index: *mut u32,
        _mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let property = self.properties.get(index as usize);
        property.cloned().ok_or_else(|| E_BOUNDS.into())
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_BOUNDS.into())
        }
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

fn effect(
    id: GUID,
    properties: Vec<IPropertyValue>,
    source: IGraphicsEffectSource,
) -> IGraphicsEffect {
    let name = RefCell::default();
    Effect {
        id,
        properties,
        source,
        name,
    }
    .into()
}

fn float(value: f32) -> Result<IPropertyValue> {
    PropertyValue::CreateSingle(value)?.cast()
}

fn enumeration(value: u32) -> Result<IPropertyValue> {
    PropertyValue::CreateUInt32(value)?.cast()
}

/// Blur, then saturation. White and black pass unchanged: what is behind the
/// glass keeps its own brightness.
fn frost(source: IGraphicsEffectSource, dpi_scale: f32) -> Result<IGraphicsEffect> {
    let blur = effect(
        CLSID_D2D1GaussianBlur,
        vec![
            float(theme::BACKDROP_BLUR * dpi_scale)?,
            enumeration(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?,
            enumeration(D2D1_BORDER_MODE_HARD.0 as u32)?,
        ],
        source,
    );
    let saturation = vec![float(theme::BACKDROP_SATURATION)?];
    Ok(effect(CLSID_D2D1Saturation, saturation, blur.cast()?))
}

/// A brush that shows what is behind each visual it fills. The blur follows the
/// DPI, because text on the desktop does as well.
pub fn backdrop_brush(compositor: &Compositor, dpi_scale: f32) -> Result<CompositionBrush> {
    let parameter = CompositionEffectSourceParameter::Create(h!("backdrop"))?;
    let factory = compositor.CreateEffectFactory(&frost(parameter.cast()?, dpi_scale)?)?;
    let brush = factory.CreateBrush()?;
    brush.SetSourceParameter(h!("backdrop"), &compositor.CreateBackdropBrush()?)?;
    // The graph is compiled asynchronously. `Pending` is not a failure.
    let status = factory.LoadStatus()?;
    if status == CompositionEffectFactoryLoadStatus::EffectTooComplex
        || status == CompositionEffectFactoryLoadStatus::Other
    {
        return Err(E_FAIL.into());
    }
    brush.cast()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn describe(effect: &IGraphicsEffect) -> (GUID, Vec<IPropertyValue>, IGraphicsEffectSource) {
        let interop: IGraphicsEffectD2D1Interop = effect.cast().unwrap();
        // SAFETY: plain getters of an object that is alive.
        unsafe {
            let count = interop.GetPropertyCount().unwrap();
            assert!(interop.GetProperty(count).is_err());
            assert_eq!(interop.GetSourceCount().unwrap(), 1);
            assert!(interop.GetSource(1).is_err());
            (
                interop.GetEffectId().unwrap(),
                (0..count)
                    .map(|i| interop.GetProperty(i).unwrap())
                    .collect(),
                interop.GetSource(0).unwrap(),
            )
        }
    }

    fn graph(dpi_scale: f32) -> IGraphicsEffect {
        let parameter = CompositionEffectSourceParameter::Create(h!("backdrop")).unwrap();
        frost(parameter.cast().unwrap(), dpi_scale).unwrap()
    }

    #[test]
    fn the_graph_blurs_then_saturates_and_nothing_else() {
        let (id, properties, source) = describe(&graph(1.0));
        assert_eq!(id, CLSID_D2D1Saturation);
        assert_eq!(properties[0].GetSingle().unwrap(), 1.25);
        let (id, properties, source) = describe(&source.cast().unwrap());
        assert_eq!(id, CLSID_D2D1GaussianBlur);
        assert_eq!(properties[1].GetUInt32().unwrap(), 1, "balanced");
        assert_eq!(properties[2].GetUInt32().unwrap(), 1, "hard border");
        let input: CompositionEffectSourceParameter = source.cast().unwrap();
        assert_eq!(input.Name().unwrap(), *h!("backdrop"));
    }

    #[test]
    fn the_blur_keeps_shapes_recognizable_at_every_dpi() {
        assert!((3.0..=5.0).contains(&theme::BACKDROP_BLUR));
        for dpi_scale in [1.0, 1.25, 1.5] {
            let (.., blur) = describe(&graph(dpi_scale));
            let (_, properties, _) = describe(&blur.cast().unwrap());
            let deviation = properties[0].GetSingle().unwrap();
            assert_eq!(deviation, theme::BACKDROP_BLUR * dpi_scale);
        }
    }

    #[test]
    fn effect_names_can_be_changed() {
        let graph = graph(1.0);
        assert!(graph.Name().unwrap().is_empty());
        graph.SetName(h!("Glass")).unwrap();
        assert_eq!(graph.Name().unwrap(), *h!("Glass"));
    }
}
