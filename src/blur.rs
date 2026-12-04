//! Live GPU backdrop blur.
//!
//! The compositor renders the scene behind its glass surfaces into an
//! offscreen texture, downsamples it and runs a Dual Kawase blur. The
//! resulting texture is sampled by the shell and window frame surfaces. The
//! locked and blanked scenes never include desktop content.

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            Bind, Color32F, Frame, Offscreen, Renderer, Texture,
            element::{Element, Id, RenderElement, utils::RescaleRenderElement},
            gles::{
                GlesError, GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform,
                UniformName, UniformType,
            },
            utils::{CommitCounter, draw_render_elements},
        },
    },
    utils::{Buffer, Physical, Point, Rectangle, Scale, Size, Transform},
};

use crate::ui::GlassRegion;

/// The blur source is rendered at a fraction of the output resolution. A
/// quarter-resolution source keeps the extra GPU cost tiny even at 4K.
const DOWNSCALE: i32 = 4;
const DEFAULT_BLUR_RADIUS: f32 = 3.0;

const KAWASE_SHADER: &str = r#"
#version 100
//_DEFINES_
precision mediump float;
uniform sampler2D tex;
uniform float alpha;
uniform vec2 texel_size;
uniform float offset;
uniform float upsample;
varying vec2 v_coords;
void main() {
    vec2 d = texel_size * offset;
    vec4 diagonals = texture2D(tex, v_coords + vec2(-d.x, -d.y));
    diagonals += texture2D(tex, v_coords + vec2( d.x, -d.y));
    diagonals += texture2D(tex, v_coords + vec2(-d.x,  d.y));
    diagonals += texture2D(tex, v_coords + vec2( d.x,  d.y));

    if (upsample > 0.5) {
        vec4 axes = texture2D(tex, v_coords + vec2(-2.0 * d.x, 0.0));
        axes += texture2D(tex, v_coords + vec2( 2.0 * d.x, 0.0));
        axes += texture2D(tex, v_coords + vec2(0.0, -2.0 * d.y));
        axes += texture2D(tex, v_coords + vec2(0.0,  2.0 * d.y));
        gl_FragColor = (diagonals * 2.0 + axes) * (alpha / 12.0);
    } else {
        vec4 center = texture2D(tex, v_coords);
        gl_FragColor = (center * 4.0 + diagonals) * (alpha / 8.0);
    }
}
"#;

const MASK_SHADER: &str = r#"
#version 100
//_DEFINES_
precision mediump float;
uniform sampler2D tex;
uniform float alpha;
uniform vec4 rect;
uniform vec2 size;
uniform float radius;
varying vec2 v_coords;
void main() {
    vec4 color = texture2D(tex, v_coords);
    vec2 local = (v_coords - rect.xy) / rect.zw * size;
    vec2 half_size = size * 0.5;
    vec2 q = abs(local - half_size) - (half_size - vec2(radius));
    float dist = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - radius;
    float mask = 1.0 - smoothstep(-1.0, 1.0, dist);
    gl_FragColor = color * (mask * alpha);
}
"#;

#[derive(Debug, Clone)]
pub struct GlassElement {
    id: Id,
    commit: CommitCounter,
    texture: GlesTexture,
    shader: GlesTexProgram,
    geometry: Rectangle<i32, Physical>,
    source: Rectangle<f64, Buffer>,
    original: Rectangle<i32, Physical>,
    output: Size<i32, Physical>,
    radius: f32,
}

impl Element for GlassElement {
    fn id(&self) -> &Id {
        &self.id
    }
    fn current_commit(&self) -> CommitCounter {
        self.commit
    }
    fn geometry(&self, _: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geometry
    }
    fn src(&self) -> Rectangle<f64, Buffer> {
        self.source
    }
}

impl RenderElement<GlesRenderer> for GlassElement {
    fn draw(
        &self,
        frame: &mut GlesFrame<'_, '_>,
        source: Rectangle<f64, Buffer>,
        destination: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _: &[Rectangle<i32, Physical>],
    ) -> Result<(), GlesError> {
        let original = self.original;
        let width = self.output.w as f32;
        let height = self.output.h as f32;
        let uniforms = [
            Uniform::new(
                "rect",
                (
                    original.loc.x as f32 / width,
                    original.loc.y as f32 / height,
                    original.size.w as f32 / width,
                    original.size.h as f32 / height,
                ),
            ),
            Uniform::new("size", (original.size.w as f32, original.size.h as f32)),
            Uniform::new("radius", self.radius),
        ];
        frame.render_texture_from_to(
            &self.texture,
            source,
            destination,
            damage,
            &[],
            Transform::Normal,
            1.0,
            Some(&self.shader),
            &uniforms,
        )
    }
}

#[derive(PartialEq)]
struct SceneElement {
    id: Id,
    commit: CommitCounter,
    geometry: Rectangle<i32, Physical>,
    source: Rectangle<f64, Buffer>,
    transform: Transform,
    alpha: f32,
}

pub struct BlurPipeline {
    scene: Option<GlesTexture>,
    temp: Option<GlesTexture>,
    blurred: Option<GlesTexture>,
    blur_size: Size<i32, Buffer>,
    kawase_size: Size<i32, Buffer>,
    blur_program: Option<GlesTexProgram>,
    mask_program: Option<GlesTexProgram>,
    radius: f32,
    captured: Option<(Size<i32, Physical>, f64, Color32F, Vec<SceneElement>)>,
    commit: CommitCounter,
    regions: Vec<(GlassRegion, Id)>,
}

impl Default for BlurPipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl BlurPipeline {
    pub fn new() -> Self {
        Self {
            scene: None,
            temp: None,
            blurred: None,
            blur_size: (0, 0).into(),
            kawase_size: (0, 0).into(),
            blur_program: None,
            mask_program: None,
            radius: DEFAULT_BLUR_RADIUS,
            captured: None,
            commit: CommitCounter::default(),
            regions: Vec::new(),
        }
    }

    /// Updates the blur strength live, without recreating the GL resources.
    pub fn set_radius(&mut self, radius: f32) {
        let radius = radius.clamp(0.0, 16.0);
        if self.radius != radius {
            self.radius = radius;
            self.captured = None;
        }
    }

    pub fn elements<E: RenderElement<GlesRenderer>>(
        &mut self,
        renderer: &mut GlesRenderer,
        scene: &[E],
        regions: &[GlassRegion],
        size: Size<i32, Physical>,
        scale: f64,
        background: Color32F,
    ) -> Result<Vec<GlassElement>, GlesError> {
        if regions.is_empty() || self.radius == 0.0 || size.w <= 0 || size.h <= 0 {
            return Ok(Vec::new());
        }
        let signature = scene
            .iter()
            .map(|element| SceneElement {
                id: element.id().clone(),
                commit: element.current_commit(),
                geometry: element.geometry(scale.into()),
                source: element.src(),
                transform: element.transform(),
                alpha: element.alpha(),
            })
            .collect();
        let captured = (size, scale, background, signature);
        if self.captured.as_ref() != Some(&captured) {
            self.prepare(renderer, scene, size, scale, background)?;
            self.captured = Some(captured);
            self.commit.increment();
        }

        let texture = self.blurred.as_ref().expect("blurred texture exists");
        let shader = self.mask_program.as_ref().expect("blur mask shader exists");
        let texture_size = texture.size();
        let previous = std::mem::take(&mut self.regions);
        let mut rendered = Vec::new();
        for region in regions {
            let original = region.rect().to_f64().to_physical(scale).to_i32_round();
            let Some(geometry) = original.intersection(Rectangle::from_size(size)) else {
                continue;
            };
            let id = previous
                .iter()
                .find(|(old, _)| old == region)
                .map_or_else(Id::new, |(_, id)| id.clone());
            let x = f64::from(texture_size.w) / f64::from(size.w);
            let y = f64::from(texture_size.h) / f64::from(size.h);
            let source = Rectangle::new(
                (f64::from(geometry.loc.x) * x, f64::from(geometry.loc.y) * y).into(),
                (
                    f64::from(geometry.size.w) * x,
                    f64::from(geometry.size.h) * y,
                )
                    .into(),
            );
            self.regions.push((*region, id.clone()));
            rendered.push(GlassElement {
                id,
                commit: self.commit,
                texture: texture.clone(),
                shader: shader.clone(),
                geometry,
                source,
                original,
                output: size,
                radius: (f64::from(region.radius) * scale) as f32,
            });
        }
        Ok(rendered)
    }

    /// Captures `elements` and produces a blurred copy of the scene.
    fn prepare<E: RenderElement<GlesRenderer>>(
        &mut self,
        renderer: &mut GlesRenderer,
        elements: &[E],
        size: Size<i32, Physical>,
        scale: f64,
        background: Color32F,
    ) -> Result<(), GlesError> {
        if size.w <= 0 || size.h <= 0 {
            return Ok(());
        }
        self.ensure_programs(renderer)?;
        let blur_size =
            Size::<i32, Buffer>::from(((size.w / DOWNSCALE).max(1), (size.h / DOWNSCALE).max(1)));
        let kawase_size =
            Size::<i32, Buffer>::from(((blur_size.w / 2).max(1), (blur_size.h / 2).max(1)));
        if self.scene.is_none() || self.blur_size != blur_size || self.kawase_size != kawase_size {
            self.scene = Some(Offscreen::<GlesTexture>::create_buffer(
                renderer,
                Fourcc::Abgr8888,
                blur_size,
            )?);
            self.temp = Some(Offscreen::<GlesTexture>::create_buffer(
                renderer,
                Fourcc::Abgr8888,
                kawase_size,
            )?);
            self.blurred = Some(Offscreen::<GlesTexture>::create_buffer(
                renderer,
                Fourcc::Abgr8888,
                blur_size,
            )?);
            self.blur_size = blur_size;
            self.kawase_size = kawase_size;
        }

        // Capture directly at quarter resolution to avoid a full-size copy
        // and a separate downsample on every backdrop change.
        {
            let scene = self.scene.as_mut().expect("scene texture exists");
            let mut target = renderer.bind(scene)?;
            let physical_size = Size::<i32, Physical>::from((blur_size.w, blur_size.h));
            let mut frame = renderer.render(&mut target, physical_size, Transform::Normal)?;
            let damage = [Rectangle::from_size(physical_size)];
            let ratio = Scale::from((
                f64::from(blur_size.w) / f64::from(size.w),
                f64::from(blur_size.h) / f64::from(size.h),
            ));
            let scaled: Vec<_> = elements
                .iter()
                .map(|element| RescaleRenderElement::from_element(element, Point::default(), ratio))
                .collect();
            frame.clear(background, &damage)?;
            draw_render_elements(&mut frame, scale, &scaled, &damage)?;
            let _ = frame.finish()?;
        }

        // Dual Kawase: gather at half the quarter-resolution target, then
        // gather back while upsampling. This gives a broad blur with two
        // inexpensive passes and avoids a large Gaussian kernel.
        self.kawase_pass(renderer, true)?;
        self.kawase_pass(renderer, false)?;
        Ok(())
    }

    fn ensure_programs(&mut self, renderer: &mut GlesRenderer) -> Result<(), GlesError> {
        if self.blur_program.is_none() {
            self.blur_program = Some(renderer.compile_custom_texture_shader(
                KAWASE_SHADER,
                &[
                    UniformName::new("texel_size", UniformType::_2f),
                    UniformName::new("offset", UniformType::_1f),
                    UniformName::new("upsample", UniformType::_1f),
                ],
            )?);
        }
        if self.mask_program.is_none() {
            self.mask_program = Some(renderer.compile_custom_texture_shader(
                MASK_SHADER,
                &[
                    UniformName::new("rect", UniformType::_4f),
                    UniformName::new("size", UniformType::_2f),
                    UniformName::new("radius", UniformType::_1f),
                ],
            )?);
        }
        Ok(())
    }

    fn kawase_pass(
        &mut self,
        renderer: &mut GlesRenderer,
        down_pass: bool,
    ) -> Result<(), GlesError> {
        let source = if down_pass {
            self.scene.clone().expect("scene texture exists")
        } else {
            self.temp.clone().expect("temp texture exists")
        };
        let program = self.blur_program.clone().expect("blur program exists");
        let source_size = if down_pass {
            self.blur_size
        } else {
            self.kawase_size
        };
        let target_size = if down_pass {
            self.kawase_size
        } else {
            self.blur_size
        };
        let target = if down_pass {
            self.temp.as_mut().expect("temp texture exists")
        } else {
            self.blurred.as_mut().expect("blurred texture exists")
        };
        let mut target = renderer.bind(target)?;
        let physical_size = Size::<i32, Physical>::from((target_size.w, target_size.h));
        let mut frame = renderer.render(&mut target, physical_size, Transform::Normal)?;
        let damage = [Rectangle::from_size(physical_size)];
        frame.clear(Color32F::new(0.0, 0.0, 0.0, 1.0), &damage)?;
        let texel = (1.0 / source_size.w as f32, 1.0 / source_size.h as f32);
        frame.render_texture_from_to(
            &source,
            Rectangle::new(
                Point::from((0.0, 0.0)),
                Size::from((source_size.w as f64, source_size.h as f64)),
            ),
            Rectangle::from_size(physical_size),
            &damage,
            &[],
            Transform::Normal,
            1.0,
            Some(&program),
            &[
                Uniform::new("texel_size", texel),
                Uniform::new("upsample", if down_pass { 0.0_f32 } else { 1.0_f32 }),
                Uniform::new(
                    "offset",
                    if down_pass {
                        self.radius.clamp(0.5, 16.0)
                    } else {
                        (self.radius * 0.5).clamp(0.5, 8.0)
                    },
                ),
            ],
        )?;
        let _ = frame.finish()?;
        Ok(())
    }
}
