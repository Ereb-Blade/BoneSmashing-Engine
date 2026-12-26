use std::path::Path;
use std::time::{Duration, Instant};

use winit::event_loop::ActiveEventLoop;
use winit::window::Window;

use crate::editor::DebugUi;

use super::{App, adaptive_render_scale_step, commands, split_update_timings};

impl App {
    pub(super) fn redraw_requested(&mut self, event_loop: &ActiveEventLoop, window: &Window) {
        let Some(renderer) = self.renderer.as_mut() else {
            return;
        };
        if !renderer.is_surface_ready() {
            window.request_redraw();
            return;
        }
        let now = Instant::now();
        let dt = now.duration_since(self.last_time).as_secs_f32().min(0.1);
        self.last_time = now;
        self.fps_frames += 1;
        self.fps_elapsed += dt;
        if self.fps_elapsed >= 0.25 {
            self.displayed_fps = self.fps_frames as f32 / self.fps_elapsed;
            self.fps_frames = 0;
            self.fps_elapsed = 0.0;
        }
        if self.benchmark.is_none() {
            self.adaptive_render_scale_elapsed += dt;
            if self.adaptive_render_scale_elapsed >= 1.0 {
                self.adaptive_render_scale_elapsed = 0.0;
                let mut settings = renderer.settings();
                if settings.adaptive_render_scale && self.displayed_fps > 0.0 {
                    let render_scale =
                        adaptive_render_scale_step(settings.render_scale, self.displayed_fps);
                    if render_scale != settings.render_scale {
                        settings.render_scale = render_scale;
                        renderer.set_settings(settings);
                    }
                }
            }
        }

        let profile_capture_active = self
            .debug_ui
            .as_ref()
            .is_some_and(DebugUi::profile_capture_active);
        let keyboard_controller_active = !profile_capture_active
            && Self::update_keyboard_animation_controller(
                &mut self.keyboard_animation_controller,
                &self.input,
                self.engine.world_mut(),
                self.debug_ui.as_mut(),
            );
        let camera_before = (
            self.engine.camera().eye,
            self.engine.camera().yaw,
            self.engine.camera().pitch,
        );
        let world_update_started = Instant::now();
        let animation_cpu_time = if profile_capture_active {
            Duration::ZERO
        } else if self.engine.simulation_mode() == crate::engine::SimulationMode::Editing {
            let started = Instant::now();
            self.engine.advance_editor_animations(dt);
            started.elapsed()
        } else {
            self.engine.tick_with_input_timed(dt, &self.input)
        };
        let world_events = self.engine.drain_world_events();
        if let Some(debug_ui) = self.debug_ui.as_mut() {
            debug_ui.record_world_events(self.engine.world(), world_events);
        }
        let pending_world_update_cpu_time = std::mem::take(&mut self.pending_world_update_cpu_time);
        let pending_animation_cpu_time = std::mem::take(&mut self.pending_animation_cpu_time);
        let animation_cpu_time = animation_cpu_time.saturating_add(pending_animation_cpu_time);
        let total_update_cpu_time = world_update_started
            .elapsed()
            .saturating_add(pending_world_update_cpu_time)
            .saturating_add(pending_animation_cpu_time);
        let (world_update_cpu_ms, animation_cpu_ms) =
            split_update_timings(total_update_cpu_time, animation_cpu_time);
        if self.gameplay_demo_mode {
            self.engine.update_frame_simulation_camera(&self.input);
        } else if !profile_capture_active && !keyboard_controller_active {
            self.camera_controller
                .update_camera(self.engine.camera_mut(), &self.input, dt);
        }
        if camera_before
            != (
                self.engine.camera().eye,
                self.engine.camera().yaw,
                self.engine.camera().pitch,
            )
            && let Some(debug_ui) = self.debug_ui.as_mut()
        {
            debug_ui.mark_scene_dirty();
        }
        self.input.reset_mouse_delta();

        renderer.record_update_timings(world_update_cpu_ms, animation_cpu_ms);

        if let Some(debug_ui) = self.debug_ui.as_mut() {
            if self
                .pending_uploads
                .poll(renderer, &mut self.engine, debug_ui)
            {
                self.keyboard_animation_controller = None;
            }
            commands::handle_scene_save_request(&mut self.engine, renderer, debug_ui);
            if !self.pending_uploads.is_in_flight()
                && let Some((_job_id, path, loaded, cpu_prepare_time)) =
                    debug_ui.take_scene_load_request()
            {
                self.pending_uploads.handle_scene_request(
                    renderer,
                    debug_ui,
                    path,
                    loaded,
                    cpu_prepare_time,
                );
            }
            if !self.pending_uploads.is_in_flight()
                && let Some((_job_id, path, loaded, cpu_prepare_time)) =
                    debug_ui.take_asset_request()
            {
                self.pending_uploads.handle_asset_request(
                    renderer,
                    debug_ui,
                    path,
                    loaded,
                    cpu_prepare_time,
                );
            }
            let render_started = Instant::now();
            let timings = renderer.poll_gpu_timings();
            let environment_load_result = renderer.poll_environment_load();
            let benchmark_capture_ready = self.benchmark.is_some()
                && debug_ui.profile_environment_ready(renderer.environment_is_loading());
            let ui_started = Instant::now();
            let editor_commands = if benchmark_capture_ready {
                debug_ui.update_profile_capture(
                    timings,
                    self.displayed_cpu_frame_time,
                    self.displayed_fps,
                );
                Vec::new()
            } else {
                let renderer_state = renderer.state_snapshot();
                let renderer_view = renderer.editor_snapshot();
                debug_ui.prepare_frame(
                    &mut self.engine,
                    window,
                    self.input.cursor_locked,
                    dt,
                    self.displayed_fps,
                    self.displayed_cpu_frame_time,
                    timings,
                    environment_load_result,
                    &renderer_state,
                    &renderer_view,
                )
            };
            commands::apply_editor_commands(
                editor_commands,
                renderer,
                &mut self.engine,
                debug_ui,
                &self.input,
                &mut self.play_mode_snapshot,
                &mut self.pending_animation_cpu_time,
                &mut self.pending_world_update_cpu_time,
                timings,
            );
            let ui_cpu_ms = if benchmark_capture_ready {
                0.0
            } else {
                ui_started.elapsed().as_secs_f32() * 1000.0
            };
            let selected_objects = if !benchmark_capture_ready
                && self.engine.simulation_mode() == crate::engine::SimulationMode::Editing
            {
                debug_ui.selected_object_ids(self.engine.world())
            } else {
                Vec::new()
            };
            let camera = *self.engine.camera();
            renderer.render(
                &camera,
                self.engine.world_mut(),
                &selected_objects,
                ui_cpu_ms,
                |device, queue, encoder, target| {
                    if benchmark_capture_ready {
                        Vec::new()
                    } else {
                        debug_ui.render(device, queue, encoder, target)
                    }
                },
            );
            if self.benchmark.is_some()
                && !self.benchmark_capture_started
                && self.debug_ui.as_ref().is_some_and(|debug_ui| {
                    debug_ui.profile_environment_ready(renderer.environment_is_loading())
                })
                && let Some(debug_ui) = self.debug_ui.as_mut()
            {
                let profile_snapshot =
                    renderer.profile_snapshot(self.engine.camera(), self.engine.world());
                debug_ui.start_profile_capture(
                    self.engine.camera(),
                    profile_snapshot,
                    self.engine.world(),
                    renderer.current_timings(),
                );
                self.benchmark_capture_started = true;
            }
            if let Some(benchmark) = self.benchmark.as_ref()
                && self.benchmark_capture_started
                && !self
                    .debug_ui
                    .as_ref()
                    .is_some_and(DebugUi::profile_capture_active)
                && !self.benchmark_finished
                && let Some(debug_ui) = self.debug_ui.as_mut()
                && let Some(status) = debug_ui.take_profile_status()
            {
                match status {
                    Ok(path) => {
                        self.benchmark_run_index += 1;
                        println!(
                            "Benchmark run {}/{}: {path}",
                            self.benchmark_run_index, benchmark.runs
                        );
                        if self.benchmark_run_index < benchmark.runs {
                            let profile_snapshot = renderer
                                .profile_snapshot(self.engine.camera(), self.engine.world());
                            debug_ui.start_profile_capture(
                                self.engine.camera(),
                                profile_snapshot,
                                self.engine.world(),
                                renderer.current_timings(),
                            );
                        } else {
                            self.benchmark_finished = true;
                            event_loop.exit();
                        }
                    }
                    Err(error) => {
                        eprintln!("Benchmark capture failed: {error}");
                        event_loop.exit();
                    }
                }
            }
            self.displayed_cpu_frame_time = render_started.elapsed().as_secs_f32() * 1000.0;
        } else {
            if let Some(result) = renderer.poll_environment_load() {
                match result {
                    Ok(Some(path)) => {
                        eprintln!("Gameplay HDR environment loaded: {}", path.display())
                    }
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("Could not load gameplay HDR environment: {error}")
                    }
                }
            }
            if !self.gameplay_environment_load_started && !renderer.environment_is_loading() {
                let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("environments")
                    .join("dikhololo_night_2k.hdr");
                if let Err(error) = renderer.begin_environment_load(path) {
                    eprintln!("Could not start gameplay HDR environment load: {error}");
                }
                self.gameplay_environment_load_started = true;
            }
            let camera = *self.engine.camera();
            renderer.render(&camera, self.engine.world_mut(), &[], 0.0, |_, _, _, _| {
                Vec::new()
            });
        }
        window.request_redraw();
    }
}
