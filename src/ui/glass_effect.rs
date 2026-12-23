//! The backdrop of a glass pane: what lies behind it, lightly blurred.
//!
//! `Compositor` takes effects as a graph of `IGraphicsEffect` objects that name
//! built-in Direct2D effects. `dwm.exe` runs the graph, and only when something
//! behind the glass changed, so it costs this process nothing. The graph is
//! compiled once. The strength of the blur is a property of the finished brush,
//! so it follows the settings and the DPI without a new graph or a new window.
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
    GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT, GRAPHICS_EFFECT_PROPERTY_MAPPING_UNKNOWN,
};
use windows::UI::Composition::{
    CompositionBrush, CompositionEffectBrush, CompositionEffectFactory,
    CompositionEffectFactoryLoadStatus, CompositionEffectSourceParameter, Compositor,
};
use windows_collections::IIterable;

use crate::ui::theme;

/// The strength of the blur, as `<effect>.<property>`.
const BLUR_AMOUNT: &HSTRING = h!("Blur.Amount");
const AMOUNT: &HSTRING = h!("Amount");

/// One built-in Direct2D effect with a single input.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    /// In the order of the effect's `D2D1_*_PROP` enumeration.
    properties: Vec<IPropertyValue>,
    /// Whether `Amount` is a name for the first property.
    adjustable: bool,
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

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        // SAFETY: the caller passes a string and two valid out pointers.
        unsafe {
            let known = self.adjustable && !name.is_null() && name.as_wide() == &AMOUNT[..];
            if known {
                index.write(0);
                mapping.write(GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT);
                Ok(())
            } else {
                mapping.write(GRAPHICS_EFFECT_PROPERTY_MAPPING_UNKNOWN);
                Err(E_INVALIDARG.into())
            }
        }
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

fn float(value: f32) -> Result<IPropertyValue> {
    PropertyValue::CreateSingle(value)?.cast()
}

fn enumeration(value: u32) -> Result<IPropertyValue> {
    PropertyValue::CreateUInt32(value)?.cast()
}

/// Blur, then saturation. White and black pass unchanged: what is behind the
/// glass keeps its own brightness.
fn frost(source: IGraphicsEffectSource) -> Result<IGraphicsEffect> {
    let blur: IGraphicsEffect = Effect {
        id: CLSID_D2D1GaussianBlur,
        properties: vec![
            float(theme::BACKDROP_BLUR)?,
            enumeration(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?,
            enumeration(D2D1_BORDER_MODE_HARD.0 as u32)?,
        ],
        adjustable: true,
        source,
        name: RefCell::new(h!("Blur").clone()),
    }
    .into();
    let saturation = Effect {
        id: CLSID_D2D1Saturation,
        properties: vec![float(theme::BACKDROP_SATURATION)?],
        adjustable: false,
        source: blur.cast()?,
        name: RefCell::default(),
    };
    Ok(saturation.into())
}

/// The compiled effect, from which each surface gets its own brush.
pub struct Frost(CompositionEffectFactory);

impl Frost {
    pub fn new(compositor: &Compositor) -> Result<Self> {
        let parameter = CompositionEffectSourceParameter::Create(h!("backdrop"))?;
        let adjustable: IIterable<HSTRING> = vec![BLUR_AMOUNT.clone()].into();
        let graph = frost(parameter.cast()?)?;
        let factory = compositor.CreateEffectFactoryWithProperties(&graph, &adjustable)?;
        // The graph is compiled asynchronously. `Pending` is not a failure.
        let status = factory.LoadStatus()?;
        if status == CompositionEffectFactoryLoadStatus::EffectTooComplex
            || status == CompositionEffectFactoryLoadStatus::Other
        {
            return Err(E_FAIL.into());
        }
        Ok(Self(factory))
    }

    pub fn brush(&self, compositor: &Compositor) -> Result<FrostBrush> {
        let brush = self.0.CreateBrush()?;
        brush.SetSourceParameter(h!("backdrop"), &compositor.CreateBackdropBrush()?)?;
        Ok(FrostBrush(brush))
    }
}

/// Shows what is behind each visual it fills, blurred.
pub struct FrostBrush(CompositionEffectBrush);

impl FrostBrush {
    /// Sets the standard deviation in pixels, effective with the next frame.
    pub fn set_blur(&self, deviation: f32) -> Result<()> {
        self.0.Properties()?.InsertScalar(BLUR_AMOUNT, deviation)
    }

    pub fn as_brush(&self) -> Result<CompositionBrush> {
        self.0.cast()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::{live_test_lock, OleGuard};
    use crate::ui::compositor::Renderer;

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

    fn graph() -> IGraphicsEffect {
        let parameter = CompositionEffectSourceParameter::Create(h!("backdrop")).unwrap();
        frost(parameter.cast().unwrap()).unwrap()
    }

    #[test]
    fn the_graph_blurs_then_saturates_and_nothing_else() {
        let (id, properties, source) = describe(&graph());
        assert_eq!(id, CLSID_D2D1Saturation);
        assert_eq!(properties[0].GetSingle().unwrap(), 1.25);
        let (id, properties, source) = describe(&source.cast().unwrap());
        assert_eq!(id, CLSID_D2D1GaussianBlur);
        assert_eq!(properties[0].GetSingle().unwrap(), theme::BACKDROP_BLUR);
        assert_eq!(properties[1].GetUInt32().unwrap(), 1, "balanced");
        assert_eq!(properties[2].GetUInt32().unwrap(), 1, "hard border");
        let input: CompositionEffectSourceParameter = source.cast().unwrap();
        assert_eq!(input.Name().unwrap(), *h!("backdrop"));
    }

    /// `Blur.Amount` must lead to the deviation, or DWM refuses the graph.
    #[test]
    fn only_the_amount_of_the_blur_can_change() {
        let saturation = graph();
        let (.., source) = describe(&saturation);
        let blur: IGraphicsEffect = source.cast().unwrap();
        assert_eq!(
            BLUR_AMOUNT.to_string_lossy(),
            format!("{}.{}", blur.Name().unwrap(), AMOUNT.to_string_lossy())
        );
        let find = |effect: &IGraphicsEffect, name: &HSTRING| {
            let interop: IGraphicsEffectD2D1Interop = effect.cast().unwrap();
            let (mut index, mut mapping) = (99, GRAPHICS_EFFECT_PROPERTY_MAPPING_UNKNOWN);
            // SAFETY: valid out pointers.
            unsafe { interop.GetNamedPropertyMapping(name, &mut index, &mut mapping) }
                .ok()
                .map(|()| (index, mapping))
        };
        let direct = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        assert_eq!(find(&blur, AMOUNT), Some((0, direct)));
        assert_eq!(find(&blur, h!("Border")), None);
        assert_eq!(find(&saturation, AMOUNT), None);
    }

    #[test]
    fn the_blur_changes_on_the_same_brush() {
        assert!((3.0..=5.0).contains(&theme::BACKDROP_BLUR), "clear glass");
        let _live = live_test_lock();
        let _ole = OleGuard::new().unwrap();
        let _renderer = Renderer::new().unwrap(); // brings the dispatcher queue
        let compositor = Compositor::new().unwrap();
        let brush = Frost::new(&compositor).unwrap().brush(&compositor).unwrap();
        let amount = |brush: &FrostBrush| {
            let mut value = 0.0;
            let properties = brush.0.Properties().unwrap();
            properties.TryGetScalar(BLUR_AMOUNT, &mut value).unwrap();
            value
        };
        for deviation in [3.5, 2.0, 12.0] {
            brush.set_blur(deviation).unwrap();
            assert_eq!(amount(&brush), deviation);
        }
    }

    #[test]
    fn effect_names_can_be_changed() {
        let graph = graph();
        graph.SetName(h!("Glass")).unwrap();
        assert_eq!(graph.Name().unwrap(), *h!("Glass"));
    }
}
