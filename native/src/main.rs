#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod attachments;
mod bench;
mod codex;
mod desktop;
mod git;
#[cfg(target_os = "macos")]
mod hangul;
mod ime;
mod jobs;
#[cfg(target_os = "macos")]
mod macos_ime;
mod storage;
mod terminal;
mod update;
mod usage;
mod workspace;

use anyhow::Result;
use egui_glow::{EguiGlow, egui_winit::winit, glow};
use glutin::{
    config::ConfigTemplateBuilder,
    context::{ContextAttributesBuilder, PossiblyCurrentContext},
    display::GetGlDisplay,
    prelude::*,
    surface::{Surface, SurfaceAttributesBuilder, WindowSurface},
};
use glutin_winit::{DisplayBuilder, GlWindow};
use std::{ffi::CString, path::PathBuf, sync::Arc, time::Instant};
use winit::{
    application::ApplicationHandler,
    dpi::LogicalSize,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    raw_window_handle::HasWindowHandle,
    window::{Window, WindowId},
};
use workspace::Workspace;

const MINT: egui::Color32 = egui::Color32::from_rgb(108, 177, 123);

struct Display {
    #[cfg(target_os = "macos")]
    hangul: hangul::Composer,
    #[cfg(target_os = "macos")]
    commit_keys: macos_ime::CommitKeys,
    ui: EguiGlow,
    surface: Surface<WindowSurface>,
    gl: PossiblyCurrentContext,
    window: Window,
}

impl Display {
    fn open(
        events: &ActiveEventLoop,
        hidden: bool,
        proxy: EventLoopProxy<Instant>,
    ) -> Result<Self> {
        let attrs = Window::default_attributes()
            .with_title("Lite IDE")
            .with_inner_size(
                if hidden && std::env::var_os("LITE_NATIVE_COMPACT").is_some() {
                    LogicalSize::new(960., 600.)
                } else {
                    LogicalSize::new(1320., 850.)
                },
            )
            .with_min_inner_size(LogicalSize::new(900., 540.))
            .with_active(!hidden)
            .with_visible(false);
        #[cfg(target_os = "macos")]
        let attrs = {
            use winit::platform::macos::WindowAttributesExtMacOS;
            attrs
                .with_titlebar_transparent(true)
                .with_title_hidden(true)
                .with_fullsize_content_view(true)
        };
        // egui는 깊이 테스트나 스텐실을 사용하지 않습니다. Retina에서도 색상 버퍼만 요청합니다.
        let template = ConfigTemplateBuilder::new()
            .with_depth_size(0)
            .with_stencil_size(0);
        let (window, config) = DisplayBuilder::new()
            .with_window_attributes(Some(attrs))
            .build(events, template, |mut configs| {
                configs.next().expect("OpenGL 구성이 없습니다.")
            })
            .map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let window = window.expect("데스크톱 창");
        let display = config.display();
        let attrs = ContextAttributesBuilder::new().build(Some(window.window_handle()?.as_raw()));
        let surface_attrs = window.build_surface_attributes(SurfaceAttributesBuilder::new())?;
        // 창과 컨텍스트는 같은 디스플레이에서 생성하며 GL 자원이 해제될 때까지 창을 유지합니다.
        let (surface, gl, loader) = unsafe {
            let surface = display.create_window_surface(&config, &surface_attrs)?;
            let gl = display
                .create_context(&config, &attrs)?
                .make_current(&surface)?;
            let loader = glow::Context::from_loader_function(|s| {
                display.get_proc_address(&CString::new(s).unwrap())
            });
            (surface, gl, loader)
        };
        let mut ui = EguiGlow::new(
            events,
            Arc::new(loader),
            None,
            Some(window.scale_factor() as f32),
            false,
        );
        // 글꼴 아틀라스의 초기 너비가 GPU의 최대 텍스처 크기까지 커지지 않도록 합니다.
        ui.egui_winit
            .set_max_texture_side(ui.painter.max_texture_side().min(4096));
        workspace::style(&ui.egui_ctx);
        ui.egui_ctx.set_request_repaint_callback(move |r| {
            if let Some(at) = Instant::now().checked_add(r.delay) {
                let _ = proxy.send_event(at);
            }
        });
        #[cfg(target_os = "macos")]
        if hidden {
            macos_ime::verify_hidden_keyboard(&window)?;
        }
        if !hidden {
            window.set_visible(true)
        }
        Ok(Self {
            #[cfg(target_os = "macos")]
            commit_keys: Default::default(),
            #[cfg(target_os = "macos")]
            hangul: hangul::Composer::new()?,
            ui,
            surface,
            gl,
            window,
        })
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        self.ui.destroy()
    }
}

struct App {
    display: Option<Display>,
    workspace: Workspace,
    proxy: EventLoopProxy<Instant>,
    next: Option<Instant>,
    benchmark: Option<bench::Benchmark>,
    failure: Option<anyhow::Error>,
}
impl App {
    fn paint(&mut self) -> Result<bool> {
        let Some(d) = &mut self.display else {
            return Ok(false);
        };
        let size = d.window.inner_size();
        if size.width == 0 || size.height == 0 {
            return Ok(false);
        }
        // 키 입력은 직전 PTY 출력이 바꾼 커서 모드와 붙여넣기 설정을 사용합니다.
        let mut focus = (self.benchmark.is_some()
            || !d.ui.egui_winit.egui_input().events.is_empty())
            && self.workspace.receive(&d.ui.egui_ctx);
        if let Some(bench) = &mut self.benchmark {
            anyhow::ensure!(
                d.window.is_visible() != Some(true),
                "테스트 창이 표시되었습니다."
            );
            bench.prepare(&mut self.workspace, &mut d.ui)?;
        }
        #[cfg(target_os = "macos")]
        d.commit_keys
            .finish(&mut d.ui.egui_winit.egui_input_mut().events);
        let after_click = self
            .workspace
            .route_input(&d.ui.egui_ctx, d.ui.egui_winit.egui_input_mut());
        // egui가 프레임의 갱신 예약을 초기화한 뒤 수신해야 새 PTY 출력의 깨우기가 유실되지 않습니다.
        d.ui.run(&d.window, |ctx| {
            focus |= self.workspace.receive(ctx);
            self.workspace.draw(ctx);
            #[cfg(target_os = "macos")]
            ctx.output_mut(|out| {
                // 영문에서도 두벌식으로 전환한 첫 키부터 직접 처리할 수 있게 합니다.
                d.hangul.active = out.ime.is_some()
                    && self.workspace.builtin_hangul()
                    && hangul::source() != hangul::Source::System;
                if d.hangul.active {
                    out.ime = None;
                } else {
                    d.hangul.reset();
                }
            });
        });
        if std::mem::take(&mut self.workspace.ime.reset) && self.benchmark.is_none() {
            // 같은 네이티브 창 안에서 입력 대상이 바뀌어도 이전 조합을 이어 쓰지 않습니다.
            #[cfg(target_os = "macos")]
            macos_ime::end_composition();
            #[cfg(target_os = "macos")]
            d.hangul.reset();
            if d.ui.egui_winit.allow_ime() {
                d.window.set_ime_allowed(false);
                d.window.set_ime_allowed(true);
            }
        }
        if !after_click.is_empty() {
            d.ui.egui_winit.egui_input_mut().events.extend(after_click);
            self.next = Some(Instant::now());
        }
        if self.benchmark.is_none() {
            if focus {
                d.window.set_minimized(false);
                d.window.focus_window();
            }
            if self.workspace.drag_title {
                let _ = d.window.drag_window();
            }
            if self.workspace.zoom_title {
                d.window.set_maximized(!d.window.is_maximized());
            }
        }
        d.ui.paint(&d.window);
        if self.workspace.is_installing() {
            return Ok(true);
        }
        if let Some(bench) = &mut self.benchmark
            && bench.verify(&mut self.workspace, &d.ui, size.into())?
        {
            return Ok(true);
        }
        d.surface.swap_buffers(&d.gl)?;
        Ok(false)
    }
}
impl ApplicationHandler<Instant> for App {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.display.is_some() {
            return;
        }
        match Display::open(events, self.benchmark.is_some(), self.proxy.clone()) {
            Ok(display) => {
                self.display = Some(display);
                self.next = Some(Instant::now())
            }
            Err(err) => {
                self.failure = Some(err);
                events.exit()
            }
        }
    }
    fn user_event(&mut self, _: &ActiveEventLoop, at: Instant) {
        self.next = Some(self.next.map_or(at, |t| t.min(at)));
    }
    fn window_event(&mut self, events: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(d) = &mut self.display else { return };
        if id != d.window.id() {
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                self.workspace.persist();
                events.exit();
                return;
            }
            WindowEvent::Resized(_) => d.window.resize_surface(&d.surface, &d.gl),
            WindowEvent::RedrawRequested => {
                self.next = Some(Instant::now());
                return;
            }
            _ => {}
        }
        #[cfg(target_os = "macos")]
        match event {
            WindowEvent::Focused(true) => macos_ime::restore_keyboard(&d.window, false),
            WindowEvent::MouseInput {
                state: winit::event::ElementState::Pressed,
                button: winit::event::MouseButton::Left,
                ..
            } => macos_ime::restore_keyboard(&d.window, true),
            _ => {}
        }
        let raw = d.ui.egui_winit.egui_input();
        let before = raw.events.len();
        let modifiers = raw.modifiers;
        let clipboard_key = modifiers.command
            && matches!(&event,WindowEvent::KeyboardInput{event,..} if event.state.is_pressed() && event.physical_key==winit::keyboard::KeyCode::KeyV);
        let repaint = d.ui.on_window_event(&d.window, &event).repaint;
        #[cfg(target_os = "macos")]
        if matches!(&event, WindowEvent::Ime(winit::event::Ime::Preedit(s, None)) if s.is_empty())
            && macos_ime::cancelled_preedit()
            && let Some(end @ egui::Event::Ime(egui::ImeEvent::Disabled)) =
                d.ui.egui_winit.egui_input_mut().events.get_mut(before)
        {
            *end = egui::Event::Ime(egui::ImeEvent::Preedit(String::new()));
        }
        #[cfg(target_os = "macos")]
        if matches!(event, WindowEvent::Ime(winit::event::Ime::Commit(_)))
            || matches!(&event, WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state.is_pressed())
        {
            d.commit_keys
                .observe(&mut d.ui.egui_winit.egui_input_mut().events, before);
        }
        // egui-winit은 클립보드가 이미지뿐이면 붙여넣기 이벤트를 만들지 않습니다.
        if clipboard_key && d.ui.egui_winit.egui_input().events.len() == before {
            d.ui.egui_winit
                .egui_input_mut()
                .events
                .push(egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: Some(egui::Key::V),
                    pressed: true,
                    repeat: false,
                    modifiers,
                });
        }
        #[cfg(target_os = "macos")]
        if d.hangul.active {
            let events = &mut d.ui.egui_winit.egui_input_mut().events;
            match &event {
                WindowEvent::KeyboardInput {
                    event,
                    is_synthetic: false,
                    ..
                } if event.state.is_pressed() => {
                    d.hangul.key_down(events, before, hangul::source());
                }
                WindowEvent::MouseInput {
                    state: winit::event::ElementState::Pressed,
                    ..
                }
                | WindowEvent::Focused(false) => d.hangul.flush(events, before),
                WindowEvent::ModifiersChanged(_) if hangul::source() != hangul::Source::Korean => {
                    d.hangul.flush(events, before)
                }
                _ => {}
            }
            if events.len() > before {
                self.next = Some(Instant::now());
            }
        }
        if repaint || clipboard_key {
            self.next = Some(Instant::now());
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if self.next.is_some_and(|at| at <= Instant::now()) {
            self.next = None;
            match self.paint() {
                Ok(true) => events.exit(),
                Ok(false) => {}
                Err(e) => {
                    self.failure = Some(e);
                    events.exit()
                }
            }
        }
        events.set_control_flow(self.next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next();
    if path.as_deref() == Some(std::ffi::OsStr::new("--attachment-mcp")) {
        return attachments::serve(
            args.next()
                .ok_or_else(|| anyhow::anyhow!("첨부 경로 누락"))?
                .into(),
        );
    }
    if path.as_deref() == Some(std::ffi::OsStr::new("--browser-mcp")) {
        let browser = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("브라우저 종류 누락"))?;
        let dir = args
            .next()
            .ok_or_else(|| anyhow::anyhow!("브라우저 출력 경로 누락"))?;
        return codex::browser::serve(&browser.to_string_lossy(), std::path::Path::new(&dir));
    }
    let hidden = path.as_deref() == Some(std::ffi::OsStr::new("--benchmark"));
    let (root, benchmark) = if hidden {
        let root = PathBuf::from(
            args.next()
                .ok_or_else(|| anyhow::anyhow!("테스트 경로가 필요합니다."))?,
        );
        (Some(root), Some(bench::Benchmark::new(args.collect())?))
    } else {
        (path.map(PathBuf::from), None)
    };
    let mut builder = EventLoop::<Instant>::with_user_event();
    #[cfg(target_os = "macos")]
    if hidden {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder
            .with_activation_policy(ActivationPolicy::Prohibited)
            .with_default_menu(false)
            .with_activate_ignoring_other_apps(false);
    }
    let events = builder.build()?;
    let mut app = App {
        display: None,
        workspace: if hidden {
            Workspace::new(root.as_deref())
        } else {
            Workspace::restore(root.as_deref())
        },
        proxy: events.create_proxy(),
        next: None,
        benchmark,
        failure: None,
    };
    let result = events.run_app(&mut app);
    app.workspace.finish_deletions();
    result?;
    if let Some(e) = app.failure {
        return Err(e);
    }
    Ok(())
}
