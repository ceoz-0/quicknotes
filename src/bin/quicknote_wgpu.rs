use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use pango::{self, WrapMode};
use pangocairo;
use quicknote::editor::{apply_editor_command, save_note_to_disk, EditorCommand, EditorState};
use wgpu::util::DeviceExt;
use winit::event::{
    ElementState, Event, KeyboardInput, ModifiersState, StartCause, VirtualKeyCode, WindowEvent,
};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::WindowBuilder;

const WINDOW_WIDTH: u32 = 900;
const WINDOW_HEIGHT: u32 = 600;
const TEXT_MARGIN: f64 = 18.0;
const CURSOR_COLOR: (f64, f64, f64) = (0.960, 0.760, 0.905);
const FG_COLOR: (f64, f64, f64) = (0.804, 0.839, 0.957);
const BG_COLOR: (f32, f32, f32) = (0.117, 0.117, 0.180);

fn main() {
    env_logger::init();
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("QuickNote (wgpu)")
        .with_inner_size(winit::dpi::LogicalSize::new(WINDOW_WIDTH, WINDOW_HEIGHT))
        .build(&event_loop)
        .expect("Failed to create window");

    let mut renderer = pollster::block_on(GpuState::new(&window));
    let mut editor = EditorState::new();
    let font_description = pango::FontDescription::from_string("Monospace 16");
    let mut modifiers = ModifiersState::empty();
    let mut last_redraw = Instant::now();
    let mut needs_redraw = true;

    event_loop.run(move |event, _, control_flow| match event {
        Event::NewEvents(StartCause::Init) => {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16));
        }
        Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
            *control_flow = ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(16));
            window.request_redraw();
        }
        Event::WindowEvent { event, .. } => match event {
            WindowEvent::CloseRequested => *control_flow = ControlFlow::Exit,
            WindowEvent::Resized(size) => {
                renderer.resize(size.width.max(1), size.height.max(1));
                needs_redraw = true;
            }
            WindowEvent::ScaleFactorChanged { new_inner_size, .. } => {
                renderer.resize(new_inner_size.width, new_inner_size.height);
                needs_redraw = true;
            }
            WindowEvent::ModifiersChanged(new_mods) => modifiers = new_mods,
            WindowEvent::ReceivedCharacter(ch) => {
                if !ch.is_control() {
                    editor.insert_text(&ch.to_string());
                    needs_redraw = true;
                }
            }
            WindowEvent::KeyboardInput { input, .. } => {
                if handle_keyboard(&input, modifiers, &mut editor) {
                    needs_redraw = true;
                }
                if should_save(&input, modifiers) {
                    let content = editor.text_snapshot();
                    let _ = save_note_to_disk("wgpu-note", content);
                }
                if should_quit(&input) {
                    *control_flow = ControlFlow::Exit;
                }
            }
            _ => {}
        },
        Event::RedrawRequested(..) => {
            if needs_redraw || last_redraw.elapsed() > Duration::from_millis(250) {
                let (width, height) = renderer.surface_size();
                let (rgba, tex_width, tex_height) =
                    render_scene(&mut editor, &font_description, width, height);
                renderer.upload_frame(&rgba, tex_width, tex_height);
                renderer.render();
                last_redraw = Instant::now();
                needs_redraw = false;
            }
        }
        _ => {}
    });
}

fn handle_keyboard(
    input: &KeyboardInput,
    modifiers: ModifiersState,
    editor: &mut EditorState,
) -> bool {
    let keycode = match input.virtual_keycode {
        Some(code) => code,
        None => return false,
    };
    match input.state {
        ElementState::Released => return false,
        ElementState::Pressed => {}
    }

    if modifiers.ctrl() {
        match keycode {
            VirtualKeyCode::Return => {
                apply_editor_command(editor, EditorCommand::InsertNewline);
                return true;
            }
            VirtualKeyCode::S => {
                let content = editor.text_snapshot();
                let _ = save_note_to_disk("wgpu-note", content);
                return false;
            }
            _ => {}
        }
    }

    let command = match keycode {
        VirtualKeyCode::Return => Some(EditorCommand::InsertNewline),
        VirtualKeyCode::Back => Some(EditorCommand::DeleteBackward),
        VirtualKeyCode::Delete => Some(EditorCommand::DeleteForward),
        VirtualKeyCode::Left => Some(EditorCommand::MoveLeft),
        VirtualKeyCode::Right => Some(EditorCommand::MoveRight),
        VirtualKeyCode::Up => Some(EditorCommand::MoveUp),
        VirtualKeyCode::Down => Some(EditorCommand::MoveDown),
        VirtualKeyCode::Home => Some(EditorCommand::MoveLineStart),
        VirtualKeyCode::End => Some(EditorCommand::MoveLineEnd),
        VirtualKeyCode::Tab => Some(EditorCommand::InsertTab),
        _ => None,
    };

    if let Some(cmd) = command {
        apply_editor_command(editor, cmd);
        true
    } else {
        false
    }
}

fn should_save(input: &KeyboardInput, modifiers: ModifiersState) -> bool {
    modifiers.ctrl()
        && input.state == ElementState::Pressed
        && matches!(
            input.virtual_keycode,
            Some(VirtualKeyCode::S | VirtualKeyCode::Return)
        )
}

fn should_quit(input: &KeyboardInput) -> bool {
    input.state == ElementState::Pressed
        && matches!(input.virtual_keycode, Some(VirtualKeyCode::Escape))
}

fn render_scene(
    editor: &mut EditorState,
    font: &pango::FontDescription,
    width: u32,
    height: u32,
) -> (Vec<u8>, u32, u32) {
    let tex_width = width.max(1);
    let tex_height = height.max(1);
    let surface = pangocairo::cairo::ImageSurface::create(
        pangocairo::cairo::Format::ARgb32,
        tex_width as i32,
        tex_height as i32,
    )
    .expect("Failed to create surface");
    let ctx = pangocairo::cairo::Context::new(&surface).expect("Failed to create cairo context");
    ctx.set_source_rgb(BG_COLOR.0 as f64, BG_COLOR.1 as f64, BG_COLOR.2 as f64);
    ctx.rectangle(0.0, 0.0, tex_width as f64, tex_height as f64);
    ctx.fill().ok();

    let layout = pangocairo::functions::create_layout(&ctx);
    layout.set_font_description(Some(font));
    layout.set_wrap(WrapMode::WordChar);
    layout.set_spacing((3 * pango::SCALE) as i32);
    layout.set_width(((tex_width as f64 - TEXT_MARGIN * 2.0) * pango::SCALE as f64) as i32);
    let text_snapshot = editor.render_text();
    layout.set_text(text_snapshot.as_str());

    ctx.save().ok();
    ctx.translate(TEXT_MARGIN, TEXT_MARGIN);
    ctx.set_source_rgb(FG_COLOR.0, FG_COLOR.1, FG_COLOR.2);
    pangocairo::functions::show_layout(&ctx, &layout);
    ctx.restore().ok();

    let caret_index = editor.cursor_byte_index() as i32;
    let caret_rect = layout.index_to_pos(caret_index);
    ctx.set_source_rgb(CURSOR_COLOR.0, CURSOR_COLOR.1, CURSOR_COLOR.2);
    let mut cursor_height = caret_rect.height() as f64 / pango::SCALE as f64;
    if cursor_height <= 0.0 {
        cursor_height = 16.0;
    }
    ctx.rectangle(
        TEXT_MARGIN + caret_rect.x() as f64 / pango::SCALE as f64,
        TEXT_MARGIN + caret_rect.y() as f64 / pango::SCALE as f64,
        2.0,
        cursor_height,
    );
    ctx.fill().ok();

    drop(ctx);
    surface.flush();
    let data = surface.take_data().expect("Failed to acquire image data");
    let rgba = argb_to_rgba(&data);
    (rgba, tex_width, tex_height)
}

fn argb_to_rgba(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks_exact(4) {
        let b = chunk[0];
        let g = chunk[1];
        let r = chunk[2];
        let a = chunk[3];
        out.extend_from_slice(&[r, g, b, a]);
    }
    out
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    position: [f32; 2],
    tex_coord: [f32; 2],
}

const VERTICES: &[Vertex] = &[
    Vertex {
        position: [-1.0, -1.0],
        tex_coord: [0.0, 1.0],
    },
    Vertex {
        position: [1.0, -1.0],
        tex_coord: [1.0, 1.0],
    },
    Vertex {
        position: [1.0, 1.0],
        tex_coord: [1.0, 0.0],
    },
    Vertex {
        position: [-1.0, 1.0],
        tex_coord: [0.0, 0.0],
    },
];

const INDICES: &[u16] = &[0, 1, 2, 0, 2, 3];

struct GpuState {
    surface: wgpu::Surface,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    vertex_buffer: wgpu::Buffer,
    index_buffer: wgpu::Buffer,
    num_indices: u32,
    bind_group_layout: wgpu::BindGroupLayout,
    texture_bind_group: Option<wgpu::BindGroup>,
    sampler: wgpu::Sampler,
    window_size: (u32, u32),
}

impl GpuState {
    async fn new(window: &winit::window::Window) -> Self {
        let instance = wgpu::Instance::default();
        let surface = unsafe { instance.create_surface(window) }.expect("Failed to create surface");
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
            })
            .await
            .expect("Failed to find adapter");
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .expect("Failed to create device");

        let size = window.inner_size();
        let surface_caps = surface.get_capabilities(&adapter);
        let format = surface_caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(surface_caps.formats[0]);

        let present_mode = surface_caps
            .present_modes
            .iter()
            .copied()
            .find(|mode| {
                matches!(
                    mode,
                    wgpu::PresentMode::Mailbox | wgpu::PresentMode::Immediate
                )
            })
            .unwrap_or(wgpu::PresentMode::Fifo);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode,
            alpha_mode: surface_caps.alpha_modes[0],
            view_formats: vec![],
        };
        surface.configure(&device, &config);

        let shader_src = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) tex_coord: vec2<f32>,
};

@vertex
fn vs_main(@location(0) position: vec2<f32>, @location(1) tex_coord: vec2<f32>) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(position, 0.0, 1.0);
    out.tex_coord = tex_coord;
    return out;
}

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var tex_sampler: sampler;

@fragment
fn fs_main(input: VsOut) -> @location(0) vec4<f32> {
    return textureSample(tex, tex_sampler, input.tex_coord);
}
"#;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quad_shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture_bind_group_layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pipeline_layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("render_pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: "vs_main",
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: "fs_main",
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
        });

        let vertex_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("vertex_buffer"),
            contents: bytemuck::cast_slice(VERTICES),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("index_buffer"),
            contents: bytemuck::cast_slice(INDICES),
            usage: wgpu::BufferUsages::INDEX,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("texture_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            vertex_buffer,
            index_buffer,
            num_indices: INDICES.len() as u32,
            bind_group_layout,
            texture_bind_group: None,
            sampler,
            window_size: (size.width, size.height),
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
            self.window_size = (width, height);
        }
    }

    fn surface_size(&self) -> (u32, u32) {
        self.window_size
    }

    fn upload_frame(&mut self, data: &[u8], width: u32, height: u32) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("frame_texture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        self.queue.write_texture(
            wgpu::ImageCopyTexture {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::ImageDataLayout {
                offset: 0,
                bytes_per_row: Some(4 * width),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("texture_bind_group"),
            layout: &self.bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });

        self.texture_bind_group = Some(bind_group);
    }

    fn render(&mut self) {
        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(_) => {
                self.surface.configure(&self.device, &self.config);
                self.surface
                    .get_current_texture()
                    .expect("Failed to acquire next surface texture")
            }
        };
        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("render_encoder"),
            });

        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("render_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: BG_COLOR.0 as f64,
                            g: BG_COLOR.1 as f64,
                            b: BG_COLOR.2 as f64,
                            a: 1.0,
                        }),
                        store: true,
                    },
                })],
                depth_stencil_attachment: None,
            });
            rpass.set_pipeline(&self.pipeline);
            rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
            rpass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint16);
            if let Some(bind_group) = &self.texture_bind_group {
                rpass.set_bind_group(0, bind_group, &[]);
            }
            rpass.draw_indexed(0..self.num_indices, 0, 0..1);
        }

        self.queue.submit(Some(encoder.finish()));
        frame.present();
    }
}
