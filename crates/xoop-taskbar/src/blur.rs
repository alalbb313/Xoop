//! Gaussian backdrop and tint for a single XAML background shape.
//! The caller owns Shape.Fill and runs attachment and teardown on its UI thread.
use std::sync::Mutex;
use windows::{
    core::{implement, IUnknown, Interface, Result, GUID, HSTRING, PCWSTR},
    Foundation::{IPropertyValue, Numerics::Vector2, PropertyValue},
    Graphics::Effects::{
        IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectSource_Impl, IGraphicsEffect_Impl,
    },
    Win32::{
        Foundation::{E_BOUNDS, E_ILLEGAL_METHOD_CALL, E_INVALIDARG},
        Graphics::Direct2D::{CLSID_D2D1GaussianBlur, D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED},
        System::WinRT::Graphics::Direct2D::{
            IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
            GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
        },
    },
    UI::{
        Color,
        Composition::{CompositionEffectSourceParameter, Visual},
        Xaml::{Hosting::ElementCompositionPreview as Preview, Shapes::Shape},
    },
};

const INPUT: &str = "Backdrop";
const PROPERTIES: [&str; 3] = ["BlurAmount", "Optimization", "BorderMode"];

// Composition consumes a Direct2D effect description through these three
// interfaces. No device or drawing surface is allocated by this descriptor.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Gaussian {
    input: IGraphicsEffectSource,
    name: Mutex<HSTRING>,
}

impl IGraphicsEffectSource_Impl for Gaussian {}

impl IGraphicsEffect_Impl for Gaussian {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Gaussian {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(PROPERTIES.len() as u32)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        let value = match index {
            0 => PropertyValue::CreateSingle(3.0)?,
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0)?,
            2 => PropertyValue::CreateUInt32(0)?, // D2D1_BORDER_MODE_SOFT
            _ => return Err(E_BOUNDS.into()),
        };
        value.cast()
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // The COM contract supplies a terminated UTF-16 name. Compare at
        // most one known property's length, stopping at the first mismatch.
        let slot = PROPERTIES.iter().position(|key| {
            key.encode_utf16()
                .chain([0])
                .enumerate()
                .all(|(i, unit)| unsafe { *name.0.add(i) == unit })
        });
        let Some(slot) = slot else {
            return Err(E_INVALIDARG.into());
        };
        // Both result locations belong to the caller for this invocation.
        unsafe {
            index.write(slot as u32);
            mapping.write(GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT);
        }
        Ok(())
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_BOUNDS.into());
        }
        Ok(self.input.clone())
    }
}

pub(super) struct Blur {
    shape: Shape,
    identity: IUnknown,
}

fn require_empty(shape: &Shape) -> Result<()> {
    match Preview::GetElementChildVisual(shape) {
        // windows-rs 0.37 maps an S_OK with a null interface to Error::OK.
        Err(e) if e.code().0 == 0 => Ok(()),
        Err(e) => Err(e),
        Ok(_) => Err(E_ILLEGAL_METHOD_CALL.into()),
    }
}

pub(super) fn attach(shape: &Shape, color: Color) -> Result<Blur> {
    require_empty(shape)?;
    let compositor = Preview::GetElementVisual(shape)?.Compositor()?;
    let input_name = HSTRING::from(INPUT);
    let input = CompositionEffectSourceParameter::Create(&input_name)?;
    let effect: IGraphicsEffect = Gaussian {
        input: input.cast()?,
        name: Mutex::new(HSTRING::from("GaussianBlur")),
    }
    .into();
    let factory = compositor.CreateEffectFactory(&effect)?;
    let brush = factory.CreateBrush()?;
    brush.SetSourceParameter(&input_name, compositor.CreateBackdropBrush()?)?;

    // Each sprite tracks its parent's full size, including after DPI changes.
    // The upper sprite contributes just the tint, leaving blur underneath it.
    let full = Vector2 { X: 1.0, Y: 1.0 };
    let stack = compositor.CreateContainerVisual()?;
    stack.SetRelativeSizeAdjustment(full)?;
    let children = stack.Children()?;
    let background = compositor.CreateSpriteVisual()?;
    background.SetRelativeSizeAdjustment(full)?;
    background.SetBrush(&brush)?;
    children.InsertAtTop(&background)?;
    if color.A != 0 {
        let tint = compositor.CreateSpriteVisual()?;
        tint.SetRelativeSizeAdjustment(full)?;
        tint.SetBrush(compositor.CreateColorBrushWithColor(color)?)?;
        children.InsertAtTop(&tint)?;
    }

    // Finish all fallible setup before touching XAML. Guard against reentry
    // while creating the effect, so another owner's visual is never replaced.
    let identity = stack.cast::<IUnknown>()?;
    require_empty(shape)?;
    Preview::SetElementChildVisual(shape, &stack)?;
    Ok(Blur {
        shape: shape.clone(),
        identity,
    })
}

impl Blur {
    fn owns_visual(&self) -> Result<bool> {
        match Preview::GetElementChildVisual(&self.shape) {
            Ok(visual) => Ok(visual.cast::<IUnknown>()?.as_raw() == self.identity.as_raw()),
            Err(error) if error.code().0 == 0 => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn attached(&self) -> bool {
        self.owns_visual().unwrap_or(false)
    }

    pub(super) fn detach(&self) -> Result<()> {
        if self.owns_visual()? {
            Preview::SetElementChildVisual(&self.shape, None::<Visual>)?;
            if self.owns_visual()? {
                return Err(E_ILLEGAL_METHOD_CALL.into());
            }
        }
        Ok(())
    }
}
impl Drop for Blur {
    fn drop(&mut self) {
        let _ = self.detach();
    }
}
