//! The red night light: only red light leaves the screen, no green and no
//! blue, in pictures, videos and emoji too (as in the phone app). It is
//! painted over the finished window, so nothing in the app has to know.
//!
//! With a graphics card the last thing drawn is a rectangle that multiplies
//! what is below by (brightness, 0, 0). The software renderer turns every
//! pixel into its brightness in red (vendor/iced_tiny_skia, `RED_LIGHT`).

use std::sync::atomic::{AtomicU32, Ordering};

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{self, Operation, Tree, Widget};
use iced::advanced::{Clipboard, Overlay, Shell, overlay, renderer};
use iced::widget::shader;
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector, mouse, wgpu};

/// Brightness steps, as on the phone.
pub const LEVELS: [f32; 6] = [0.18, 0.26, 0.36, 0.5, 0.7, 1.0];

/// Percent; 0 = off.
static LEVEL: AtomicU32 = AtomicU32::new(0);

pub fn set(level: Option<f32>) {
    let percent = level.map_or(0, |l| (l.clamp(0.1, 1.0) * 100.0).round() as u32);
    LEVEL.store(percent, Ordering::Relaxed);
    iced_tiny_skia::window::compositor::RED_LIGHT.store(percent, Ordering::Relaxed);
}

fn level() -> Option<f32> {
    match LEVEL.load(Ordering::Relaxed) {
        0 => None,
        p => Some(p as f32 / 100.0),
    }
}

/// Multiplies everything drawn so far by (level, 0, 0).
#[derive(Debug, Clone, Copy)]
struct Light(f32);

impl<M> shader::Program<M> for Light {
    type State = ();
    type Primitive = Light;
    fn draw(&self, _: &(), _: mouse::Cursor, _: Rectangle) -> Light {
        *self
    }
}

struct Pipeline {
    draw: wgpu::RenderPipeline,
    /// The window is blended in linear light.
    linear: bool,
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        // One big triangle over the window; the brightness comes as the
        // instance number (per mille), so no buffer is needed.
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("red light"),
            source: wgpu::ShaderSource::Wgsl(
                "struct Out { @builtin(position) at: vec4<f32>, @location(0) @interpolate(flat) light: u32 }
                 @vertex fn vs(@builtin(vertex_index) i: u32, @builtin(instance_index) light: u32) -> Out {
                     var out: Out;
                     out.at = vec4<f32>(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1), 0.0, 1.0);
                     out.light = light;
                     return out;
                 }
                 @fragment fn fs(v: Out) -> @location(0) vec4<f32> { return vec4<f32>(f32(v.light) / 1000.0, 0.0, 0.0, 1.0); }"
                    .into(),
            ),
        });
        let times = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::Src, operation: wgpu::BlendOperation::Add };
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("red light"), bind_group_layouts: &[], push_constant_ranges: &[] });
        let draw = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("red light"),
            layout: Some(&layout),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: Some(wgpu::BlendState { color: times, alpha: times }), write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
        });
        Self { draw, linear: format.is_srgb() }
    }
}

impl shader::Primitive for Light {
    type Pipeline = Pipeline;
    fn prepare(&self, _: &mut Pipeline, _: &wgpu::Device, _: &wgpu::Queue, _: &Rectangle, _: &shader::Viewport) {}
    fn draw(&self, pipeline: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        // The same brightness for the eye as in the software renderer.
        let light = if pipeline.linear { self.0.powf(2.2) } else { self.0 };
        let light = (light * 1000.0).round() as u32;
        pass.set_pipeline(&pipeline.draw);
        pass.draw(0..3, light..light + 1);
        true
    }
}

fn paint(renderer: &mut iced::Renderer, bounds: Rectangle, light: f32) {
    use iced::advanced::Renderer as _;
    // The software renderer does it by itself (see above).
    if !matches!(renderer, iced::Renderer::Primary(_)) {
        return;
    }
    renderer.with_layer(bounds, |renderer| {
        let rect: Element<'_, ()> = iced::widget::shader(Light(light)).width(Length::Fill).height(Length::Fill).into();
        let node = layout::Node::new(bounds.size());
        let at = Layout::with_offset(Vector::new(bounds.x, bounds.y), &node);
        rect.as_widget().draw(&Tree::new(&rect), renderer, &Theme::Dark, &renderer::Style::default(), at, mouse::Cursor::Unavailable, &bounds);
    });
}

/// The whole window under the red light (when it is on). Always in place, so
/// switching keeps every scroll position.
pub fn light<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Window { content: content.into() })
}

struct Window<'a, Message> {
    content: Element<'a, Message>,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Window<'_, Message> {
    fn tag(&self) -> widget::tree::Tag {
        self.content.as_widget().tag()
    }
    fn state(&self) -> widget::tree::State {
        self.content.as_widget().state()
    }
    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(tree, layout, renderer, operation);
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &iced::Renderer) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
    fn draw(&self, tree: &Tree, renderer: &mut iced::Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        self.content.as_widget().draw(tree, renderer, theme, style, layout, cursor, viewport);
        if let Some(l) = level() {
            paint(renderer, layout.bounds(), l);
        }
    }
    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let window = layout.bounds();
        let inner = self.content.as_widget_mut().overlay(tree, layout, renderer, viewport, translation)?;
        Some(if level().is_some() { overlay::Element::new(Box::new(Lit { inner, window })) } else { inner })
    }
}

/// Tooltips and drop-down lists, drawn after the window: the light goes over
/// them too. What is below has been dimmed already, so only their own boxes
/// are dimmed; the rest of the window just stays red.
struct Lit<'a, Message> {
    inner: overlay::Element<'a, Message, Theme, iced::Renderer>,
    window: Rectangle,
}

/// The boxes of an overlay: a layout as big as the window only groups others.
fn boxes(layout: Layout<'_>, window: Rectangle) -> Vec<Rectangle> {
    let b = layout.bounds();
    if b.width * b.height < 0.8 * window.width * window.height {
        return vec![b];
    }
    layout.children().flat_map(|c| boxes(c, window)).collect()
}

impl<Message> Overlay<Message, Theme, iced::Renderer> for Lit<'_, Message> {
    fn layout(&mut self, renderer: &iced::Renderer, bounds: Size) -> layout::Node {
        self.inner.as_overlay_mut().layout(renderer, bounds)
    }
    fn draw(&self, renderer: &mut iced::Renderer, theme: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor) {
        self.inner.as_overlay().draw(renderer, theme, style, layout, cursor);
        paint(renderer, self.window, 1.0);
        if let Some(l) = level() {
            for b in boxes(layout, self.window) {
                paint(renderer, b, l);
            }
        }
    }
    fn operate(&mut self, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        self.inner.as_overlay_mut().operate(layout, renderer, operation);
    }
    fn update(&mut self, event: &Event, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &iced::Renderer, clipboard: &mut dyn Clipboard, shell: &mut Shell<'_, Message>) {
        self.inner.as_overlay_mut().update(event, layout, cursor, renderer, clipboard, shell);
    }
    fn mouse_interaction(&self, layout: Layout<'_>, cursor: mouse::Cursor, renderer: &iced::Renderer) -> mouse::Interaction {
        self.inner.as_overlay().mouse_interaction(layout, cursor, renderer)
    }
    fn overlay<'b>(&'b mut self, layout: Layout<'b>, renderer: &iced::Renderer) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let window = self.window;
        self.inner.as_overlay_mut().overlay(layout, renderer).map(|inner| overlay::Element::new(Box::new(Lit { inner, window })))
    }
    fn index(&self) -> f32 {
        self.inner.as_overlay().index()
    }
}
