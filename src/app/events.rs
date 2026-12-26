use super::*;
use winit::{
    application::ApplicationHandler,
    dpi::PhysicalSize,
    event::{DeviceEvent, DeviceId, ElementState, WindowEvent},
    event_loop::ActiveEventLoop,
    keyboard::{KeyCode, PhysicalKey},
    window::{CursorGrabMode, Fullscreen, Window, WindowId},
};

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            let mut window_attributes =
                Window::default_attributes().with_title("BoneSmashing Engine");
            if let Some(benchmark) = &self.benchmark {
                if benchmark.fullscreen {
                    window_attributes = window_attributes
                        .with_decorations(false)
                        .with_fullscreen(Some(Fullscreen::Borderless(None)));
                } else {
                    window_attributes = window_attributes
                        .with_inner_size(PhysicalSize::new(benchmark.width, benchmark.height));
                }
            }
            let window = match event_loop.create_window(window_attributes) {
                Ok(window) => Arc::new(window),
                Err(error) => {
                    eprintln!("Could not create application window: {error}");
                    event_loop.exit();
                    return;
                }
            };
            let size = window.inner_size();
            if size.width > 0 && size.height > 0 {
                self.engine.camera_mut().aspect = size.width as f32 / size.height as f32;
            }
            self.last_time = Instant::now();
            match pollster::block_on(Renderer::new(window.clone())) {
                Ok(renderer) => {
                    let mut debug_ui =
                        DebugUi::new(&window, &renderer.device, renderer.surface_format());
                    if self.benchmark.is_some() {
                        debug_ui.set_visible(false);
                    }
                    self.debug_ui = Some(debug_ui);
                    self.renderer = Some(renderer);
                    self.window = Some(window.clone());
                }
                Err(error) => {
                    eprintln!("Could not initialize renderer: {error}");
                    event_loop.exit();
                    return;
                }
            }

            if should_load_gameplay_scene(self.gameplay_demo_mode, &self.engine) {
                let scene_path = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("scenes")
                    .join("training_yard.bse-scene");
                let gameplay_scene = crate::scene::load_scene(&scene_path)
                    .and_then(prepare_loaded_scene)
                    .and_then(|loaded| {
                        let renderer = self
                            .renderer
                            .as_mut()
                            .ok_or_else(|| "Gameplay renderer is unavailable".to_owned())?;
                        restore_scene(renderer, loaded)
                    });
                match gameplay_scene {
                    Ok((world, file, animation_models)) => {
                        if let Err(error) = self.start_gameplay_demo(world, file, animation_models)
                        {
                            eprintln!("Could not initialize gameplay character: {error}");
                            event_loop.exit();
                            return;
                        }
                    }
                    Err(error) => {
                        eprintln!("Could not load gameplay scene: {error}");
                        event_loop.exit();
                        return;
                    }
                }
                self.debug_ui = None;
                window.set_title("BoneSmashing Engine - Gameplay Demo");
                eprintln!("Gameplay demo: WASD move, Shift run, Space jump, E spawn cube, G wave");
            } else if let Some(scene_path) = self.startup_scene.clone() {
                match self
                    .pending_uploads
                    .begin_startup_scene_load(scene_path.clone())
                {
                    Ok(()) => {
                        if let Some(debug_ui) = self.debug_ui.as_mut() {
                            debug_ui.set_scene_status(Ok(format!(
                                "Loading startup scene {} in background...",
                                scene_path.display()
                            )));
                        }
                        window.request_redraw();
                        return;
                    }
                    Err(error) => {
                        eprintln!(
                            "Could not start startup scene loading {}: {error}",
                            scene_path.display()
                        );
                        event_loop.exit();
                        return;
                    }
                }
            } else if let (Some(benchmark), Some(renderer), Some(debug_ui)) = (
                self.benchmark.clone(),
                self.renderer.as_mut(),
                self.debug_ui.as_mut(),
            ) && benchmark.object_count.is_none()
            {
                match crate::scene::load_scene(&benchmark.scene_path)
                    .and_then(prepare_loaded_scene)
                    .and_then(|loaded| restore_scene(renderer, loaded))
                {
                    Ok((world, file, animation_models)) => {
                        self.engine
                            .apply_loaded_scene(world, &file, animation_models);
                        self.keyboard_animation_controller = None;
                        if let Some(settings) = file.renderer_settings {
                            let mut settings: RendererSettings = settings.into();
                            if let Some(render_scale) = benchmark.render_scale {
                                settings.render_scale = render_scale;
                            }
                            if let Some(shadows_enabled) = benchmark.shadows_enabled {
                                settings.shadows_enabled = shadows_enabled;
                            }
                            if let Some(shadow_pcf_samples) = benchmark.shadow_pcf_samples {
                                settings.shadow_pcf_samples = shadow_pcf_samples;
                            }
                            if let Some(msaa_samples) = benchmark.msaa_samples {
                                settings.msaa_samples = msaa_samples;
                            }
                            renderer.set_settings(settings);
                            if let Some(requested) = benchmark.msaa_samples
                                && renderer.settings().msaa_samples != requested
                            {
                                eprintln!(
                                    "Requested benchmark MSAA {requested}x is unsupported; using {}x",
                                    renderer.settings().msaa_samples
                                );
                            }
                        } else if benchmark.render_scale.is_some()
                            || benchmark.shadows_enabled.is_some()
                            || benchmark.shadow_pcf_samples.is_some()
                            || benchmark.msaa_samples.is_some()
                        {
                            let mut settings = renderer.settings();
                            if let Some(render_scale) = benchmark.render_scale {
                                settings.render_scale = render_scale;
                            }
                            if let Some(shadows_enabled) = benchmark.shadows_enabled {
                                settings.shadows_enabled = shadows_enabled;
                            }
                            if let Some(shadow_pcf_samples) = benchmark.shadow_pcf_samples {
                                settings.shadow_pcf_samples = shadow_pcf_samples;
                            }
                            if let Some(msaa_samples) = benchmark.msaa_samples {
                                settings.msaa_samples = msaa_samples;
                            }
                            renderer.set_settings(settings);
                            if let Some(requested) = benchmark.msaa_samples
                                && renderer.settings().msaa_samples != requested
                            {
                                eprintln!(
                                    "Requested benchmark MSAA {requested}x is unsupported; using {}x",
                                    renderer.settings().msaa_samples
                                );
                            }
                        }
                        debug_ui
                            .scene_loaded(benchmark.scene_path.clone(), file.environment.clone());
                        eprintln!("Benchmark scene loaded: {}", benchmark.scene_path.display());
                    }
                    Err(error) => {
                        eprintln!(
                            "Could not load benchmark scene {}: {error}",
                            benchmark.scene_path.display()
                        );
                        event_loop.exit();
                        return;
                    }
                }
            } else if let (Some(benchmark), Some(renderer), Some(debug_ui)) = (
                self.benchmark.clone(),
                self.renderer.as_mut(),
                self.debug_ui.as_mut(),
            ) && let Some(object_count) = benchmark.object_count
            {
                self.engine
                    .replace_world(build_object_benchmark_world(object_count));
                let mut settings = renderer.settings();
                settings.render_scale = benchmark.render_scale.unwrap_or(1.0);
                settings.shadows_enabled = benchmark.shadows_enabled.unwrap_or(false);
                settings.shadow_pcf_samples = benchmark.shadow_pcf_samples.unwrap_or(8);
                settings.msaa_samples = benchmark.msaa_samples.unwrap_or(1);
                settings.unlocked_fps = true;
                renderer.set_settings(settings);
                let scene_path = PathBuf::from(format!("synthetic://objects/{object_count}"));
                debug_ui.scene_loaded(scene_path, None);
                eprintln!("Synthetic benchmark scene loaded: {object_count} objects");
            } else {
                self.engine.world_mut().add_object(
                    RenderObject::new(
                        Transform::from_translation(Vec3::new(0.0, -1.0, 0.0)),
                        MESH_PLANE,
                        MATERIAL_DEFAULT,
                    )
                    .with_component(ObjectComponent::BoxCollider {
                        center: [0.0, -0.01, 0.0],
                        half_extents: [10.0, 0.01, 10.0],
                    }),
                );

                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(-2.0, -0.32, 0.0),
                        Quat::IDENTITY,
                        Vec3::splat(0.68),
                    ),
                    MESH_SPHERE,
                    MATERIAL_GOLD,
                ));
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(0.0, -0.32, 0.0),
                        Quat::IDENTITY,
                        Vec3::splat(0.68),
                    ),
                    MESH_SPHERE,
                    MATERIAL_SILVER,
                ));
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(2.0, -0.32, 0.0),
                        Quat::IDENTITY,
                        Vec3::splat(0.68),
                    ),
                    MESH_SPHERE,
                    MATERIAL_GLASS,
                ));
            }

            if should_load_sample_assets(
                self.sample_assets_mode,
                self.benchmark.as_ref(),
                self.gameplay_demo_mode,
            ) {
                let rotating_cube_id = self.engine.world_mut().add_object(RenderObject::new(
                    Transform::from_translation(Vec3::new(0.0, 0.0, -2.0)),
                    MESH_CUBE,
                    MATERIAL_DEFAULT,
                ));
                self.engine
                    .world_mut()
                    .set_object_components(
                        rotating_cube_id,
                        vec![ObjectComponent::Spin {
                            axis: [0.0, 1.0, 0.0],
                            degrees_per_second: 60.0,
                        }],
                    )
                    .expect("new rotating cube must accept its component");
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(Vec3::new(-3.0, 0.0, -2.0), Quat::IDENTITY, Vec3::splat(0.5)),
                    MESH_CUBE,
                    MATERIAL_RED_SHINY,
                ));
                self.engine.world_mut().add_object(RenderObject::new(
                    Transform::new(
                        Vec3::new(3.0, 0.5, -2.0),
                        Quat::from_rotation_z(45.0_f32.to_radians()),
                        Vec3::new(0.8, 1.8, 0.8),
                    ),
                    MESH_CUBE,
                    MATERIAL_CHROME,
                ));

                let sample_model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("assets")
                    .join("models")
                    .join("Verity.glb");
                if let Some(renderer) = self.renderer.as_mut() {
                    match renderer.load_gltf(&sample_model) {
                        Ok(model) => {
                            let group = self.engine.world_mut().add_model_group(
                                sample_model
                                    .file_stem()
                                    .and_then(|name| name.to_str())
                                    .unwrap_or("Model"),
                                sample_model.clone(),
                                Transform::new(
                                    Vec3::new(0.0, 1.5, -4.0),
                                    Quat::IDENTITY,
                                    Vec3::splat(0.75),
                                ),
                            );
                            match create_gltf_node_groups(
                                self.engine.world_mut(),
                                group,
                                &model.node_hierarchy,
                            ) {
                                Ok(node_ids) => {
                                    if !model.animations.is_empty()
                                        && let Some(group) =
                                            self.engine.world_mut().model_group_mut(group)
                                    {
                                        group.animation_clips = model
                                            .animations
                                            .iter()
                                            .map(|animation| ModelAnimationClip {
                                                name: animation.name.clone(),
                                                duration: animation.duration,
                                            })
                                            .collect();
                                        group.animation = Some(ModelAnimationPlayback {
                                            playing: true,
                                            keyboard_control: AnimationKeyboardControl::for_clips(
                                                &group.animation_clips,
                                            ),
                                            ..ModelAnimationPlayback::default()
                                        });
                                    }
                                    for (instance_index, instance) in
                                        model.instances.iter().enumerate()
                                    {
                                        let Some(&node_id) = node_ids.get(instance.node_index)
                                        else {
                                            eprintln!(
                                                "Sample model instance {instance_index} references missing glTF node {}",
                                                instance.node_index
                                            );
                                            continue;
                                        };
                                        let Some(object_id) =
                                            self.engine.world_mut().add_group_object(
                                                group,
                                                RenderObject::new(
                                                    Transform::default(),
                                                    instance.mesh_id,
                                                    instance.material_id,
                                                )
                                                .with_name(instance.name.clone())
                                                .with_skin_matrices(instance.skin_matrices.clone())
                                                .with_morph_weights(instance.morph_weights.clone())
                                                .with_morph_target_names(
                                                    instance.morph_target_names.clone(),
                                                )
                                                .with_asset_source(
                                                    sample_model.clone(),
                                                    instance_index,
                                                ),
                                            )
                                        else {
                                            eprintln!("Could not create sample model object");
                                            continue;
                                        };
                                        if let Err(error) = self
                                            .engine
                                            .world_mut()
                                            .set_object_parent_node(object_id, Some(node_id))
                                        {
                                            eprintln!(
                                                "Could not attach sample model part to its glTF node: {error}"
                                            );
                                        }
                                    }
                                }
                                Err(error) => {
                                    eprintln!("Could not create sample model hierarchy: {error}");
                                }
                            }
                            if let Some(animation) = model.animations.first() {
                                eprintln!("Loaded skeletal animation '{}'", animation.name);
                                self.engine
                                    .register_animation_model(sample_model.clone(), model);
                            }
                        }

                        Err(error) => eprintln!("Не удалось загрузить glTF-модель: {error}"),
                    }

                    let obj_model = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("assets")
                        .join("models")
                        .join("sample.obj");
                    match renderer.load_obj(&obj_model) {
                        Ok(mesh_id) => {
                            let group = self.engine.world_mut().add_model_group(
                                "sample",
                                obj_model.clone(),
                                Transform::new(
                                    Vec3::new(4.0, 0.0, -4.0),
                                    Quat::IDENTITY,
                                    Vec3::splat(0.6),
                                ),
                            );
                            self.engine.world_mut().add_group_object(
                                group,
                                RenderObject::new(Transform::default(), mesh_id, MATERIAL_DEFAULT)
                                    .with_name("sample")
                                    .with_asset_source(obj_model, 0),
                            );
                        }
                        Err(error) => eprintln!("Не удалось загрузить OBJ-модель: {error}"),
                    }
                }
            }
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        if self.input.cursor_locked
            && let DeviceEvent::MouseMotion { delta } = event
        {
            self.input.process_mouse_motion(delta);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let Some(window) = self.window.clone() else {
            return;
        };
        let ui_consumed = self
            .debug_ui
            .as_mut()
            .is_some_and(|debug_ui| debug_ui.on_window_event(&window, &event));
        let camera_control_mode = self
            .debug_ui
            .as_ref()
            .map(DebugUi::camera_control_mode)
            .unwrap_or(CameraControlMode::ClickToCapture);
        let camera_look_button = self
            .debug_ui
            .as_ref()
            .map(DebugUi::camera_look_button)
            .unwrap_or(CameraLookButton::Right);
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                let Some(renderer) = self.renderer.as_mut() else {
                    return;
                };
                if size.width > 0 && size.height > 0 {
                    renderer.resize(size.width, size.height);
                    self.engine.camera_mut().aspect = size.width as f32 / size.height as f32;
                } else {
                    renderer.resize(0, 0);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let is_pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(keycode) = event.physical_key {
                    if !ui_consumed
                        || keycode == KeyCode::F1
                        || keycode == KeyCode::Escape
                        || !is_pressed
                    {
                        self.input.process_key(keycode, is_pressed);
                    }
                    if self.engine.has_frame_simulation()
                        && self.engine.simulation_mode() == crate::engine::SimulationMode::Playing
                        && is_pressed
                    {
                        for action in self.input.take_action_edges() {
                            self.engine.handle_frame_action(action);
                        }
                    }
                    if keycode == KeyCode::F1
                        && is_pressed
                        && let Some(debug_ui) = self.debug_ui.as_mut()
                    {
                        debug_ui.toggle();
                    }
                    if keycode == KeyCode::Escape && is_pressed {
                        let _ = window.set_cursor_grab(CursorGrabMode::None);
                        window.set_cursor_visible(true);
                        self.input.cursor_locked = false;
                        self.input.reset_mouse_delta();
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let should_capture = match camera_control_mode {
                    CameraControlMode::ClickToCapture => {
                        state == ElementState::Pressed && button == winit::event::MouseButton::Left
                    }
                    CameraControlMode::HoldMouseButton => {
                        button == camera_look_button.mouse_button()
                            && state == ElementState::Pressed
                    }
                };
                let should_release = camera_control_mode == CameraControlMode::HoldMouseButton
                    && button == camera_look_button.mouse_button()
                    && state == ElementState::Released
                    && self.input.cursor_locked;
                if should_release {
                    let _ = window.set_cursor_grab(CursorGrabMode::None);
                    window.set_cursor_visible(true);
                    self.input.cursor_locked = false;
                    self.input.reset_mouse_delta();
                } else if should_capture && !ui_consumed && !self.input.cursor_locked {
                    match window
                        .set_cursor_grab(CursorGrabMode::Confined)
                        .or_else(|_| window.set_cursor_grab(CursorGrabMode::Locked))
                    {
                        Ok(()) => {
                            window.set_cursor_visible(false);
                            self.input.cursor_locked = true;
                            self.input.reset_mouse_delta();
                        }
                        Err(error) => eprintln!("failed to capture cursor: {error}"),
                    }
                }
            }
            WindowEvent::Focused(false) => {
                let _ = window.set_cursor_grab(CursorGrabMode::None);
                window.set_cursor_visible(true);
                self.input.cursor_locked = false;
                self.input.clear();
                self.last_time = Instant::now();
            }
            WindowEvent::RedrawRequested => self.redraw_requested(event_loop, &window),
            _ => {}
        }
    }
}
