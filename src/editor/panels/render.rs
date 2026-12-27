use crate::asset::MaterialParams;
use crate::render_settings::RendererSettings;
use crate::renderer::state::RenderTimings;

use super::super::ProfileCapture;

pub(in crate::editor) struct RenderPanelActions {
    pub(in crate::editor) load_environment: bool,
    pub(in crate::editor) pick_environment: bool,
    pub(in crate::editor) start_profile_capture: bool,
}

pub(in crate::editor) struct RenderPanelContext<'a> {
    pub(in crate::editor) ui: &'a mut egui::Ui,
    pub(in crate::editor) frame_time: f32,
    pub(in crate::editor) fps: f32,
    pub(in crate::editor) cpu_frame_time: f32,
    pub(in crate::editor) timings: RenderTimings,
    pub(in crate::editor) supported_msaa_samples: &'a [u32],
    pub(in crate::editor) environment_name: &'a str,
    pub(in crate::editor) environment_mip_count: u32,
    pub(in crate::editor) environment_is_loading: bool,
    pub(in crate::editor) material_labels: &'a [&'a str],
    pub(in crate::editor) settings: &'a mut RendererSettings,
    pub(in crate::editor) selected_params: &'a mut MaterialParams,
    pub(in crate::editor) selected_material: &'a mut usize,
    pub(in crate::editor) material_count: usize,
    pub(in crate::editor) profile_capture: &'a mut Option<ProfileCapture>,
    pub(in crate::editor) profile_status: &'a mut Option<Result<String, String>>,
    pub(in crate::editor) environment_dialog: bool,
    pub(in crate::editor) environment_path: &'a mut String,
    pub(in crate::editor) status: &'a Option<Result<String, String>>,
}

pub(in crate::editor) fn draw_render_panel(panel: RenderPanelContext<'_>) -> RenderPanelActions {
    let ui = panel.ui;
    let frame_time = panel.frame_time;
    let fps = panel.fps;
    let cpu_frame_time = panel.cpu_frame_time;
    let timings = panel.timings;
    let supported_msaa_samples = panel.supported_msaa_samples;
    let environment_name = panel.environment_name;
    let environment_mip_count = panel.environment_mip_count;
    let environment_is_loading = panel.environment_is_loading;
    let material_labels = panel.material_labels;
    let mut settings = *panel.settings;
    let mut selected_params = *panel.selected_params;
    let mut selected_material = *panel.selected_material;
    let material_count = panel.material_count;
    let mut profile_capture = std::mem::take(panel.profile_capture);
    let mut profile_status = std::mem::take(panel.profile_status);
    let environment_dialog = panel.environment_dialog;
    let environment_path = panel.environment_path;
    let status = panel.status;
    let mut actions = RenderPanelActions {
        load_environment: false,
        pick_environment: false,
        start_profile_capture: false,
    };

    egui::CollapsingHeader::new("Performance")
    .default_open(false)
    .show(ui, |ui| {
        ui.small(format!(
            "Frame {:.2} ms  |  {:.1} FPS",
            frame_time * 1000.0,
            fps
        ));
        ui.small(format!(
            "CPU {:.2} ms  |  UI {:.2} ms  |  Scene {:.2} ms",
            cpu_frame_time, timings.ui_cpu_ms, timings.scene_cpu_ms
        ));
        ui.small(format!(
            "Acquire {:.2} ms  |  Submit {:.2} ms",
            timings.acquire_cpu_ms, timings.encode_submit_cpu_ms
        ));
        ui.small(format!(
            "Update {:.2} ms  |  Animation {:.2} ms  |  Transforms {:.2} ms",
            timings.world_update_cpu_ms,
            timings.animation_cpu_ms,
            timings.world_transform_cpu_ms
        ));
        ui.small(format!(
            "Traversal {:.2} ms  |  Batch rebuild {:.2} ms  |  Draw prep {:.2} ms",
            timings.scene_traversal_cpu_ms,
            timings.batch_rebuild_cpu_ms,
            timings.draw_prep_cpu_ms
        ));
        let gpu_text = timings
            .gpu_frame_ms
            .map_or("unavailable".to_owned(), |time| {
                format!("{time:.2} ms")
            });
        let shadow_text = timings
            .gpu_shadow_map_ms
            .map_or("unavailable".to_owned(), |time| {
                format!("{time:.2} ms")
            });
        let opaque_text = timings
            .gpu_opaque_pass_ms
            .map_or("unavailable".to_owned(), |time| {
                format!("{time:.2} ms")
            });
        let transparent_text = timings
            .gpu_transparent_pass_ms
            .map_or("unavailable".to_owned(), |time| {
                format!("{time:.2} ms")
            });
        let glass_text = timings
            .gpu_glass_pass_ms
            .map_or("unavailable".to_owned(), |time| {
                format!("{time:.2} ms")
            });
        let postprocess_text = timings
            .gpu_postprocess_pass_ms
            .map_or("unavailable".to_owned(), |time| {
                format!("{time:.2} ms")
            });
        ui.small(format!(
            "GPU render: {gpu_text} | Draw calls: {}",
            timings.draw_calls
        ));
        ui.small(format!(
            "GPU passes: shadow {shadow_text} | opaque {opaque_text} | transparent {transparent_text}"
        ));
        ui.small(format!(
            "GPU passes: glass {glass_text} | postprocess {postprocess_text}"
        ));
        ui.small(format!(
            "Triangles: {} | Meshes: {} | Materials: {}",
            timings.triangle_count,
            timings.active_meshes,
            timings.active_materials
        ));
        for (level, stats) in timings.lod_levels.iter().enumerate() {
            ui.small(format!(
                "LOD {level}: {} instances | {} triangles",
                stats.instances, stats.triangles
            ));
        }
        ui.small(format!(
            "Batches: {} | Instances: {}",
            timings.render_batches,
            timings.active_instances
        ));
        if let Some(progress) = profile_capture
            .as_ref()
            .map(ProfileCapture::progress_text)
        {
            ui.small(progress);
            if ui.button("Cancel profile capture").clicked() {
                profile_capture = None;
                profile_status =
                    Some(Ok("Profile capture cancelled".to_owned()));
            }
        } else if ui.button("Capture current view (10 s)").clicked()
        {
            actions.start_profile_capture = true;
            profile_status = Some(Ok("Profile capture started".to_owned()));
        }
        if let Some(status) = &profile_status {
            match status {
                Ok(message) => {
                    ui.small(message);
                }
                Err(error) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, error);
                }
            }
        }
    });
    ui.collapsing("Render settings", |ui| {
        ui.add(
            egui::Slider::new(&mut settings.key_light_yaw_degrees, -180.0..=180.0)
                .text("Key light yaw"),
        );
        ui.add(
            egui::Slider::new(&mut settings.key_light_elevation_degrees, -89.0..=-5.0)
                .text("Key light elevation"),
        );
        ui.add(egui::Slider::new(&mut settings.key_light_intensity, 0.0..=8.0).text("Key light"));
        ui.add(egui::Slider::new(&mut settings.fill_light_intensity, 0.0..=4.0).text("Fill light"));
        ui.add(
            egui::Slider::new(&mut settings.environment_intensity, 0.0..=2.0).text("Environment"),
        );
        ui.add(egui::Slider::new(&mut settings.exposure_ev, -10.0..=3.0).text("Exposure (EV)"));
        ui.checkbox(&mut settings.bloom_enabled, "Bloom");
        ui.add_enabled(
            settings.bloom_enabled,
            egui::Slider::new(&mut settings.bloom_intensity, 0.0..=1.0).text("Bloom intensity"),
        );
        ui.add_enabled(
            settings.bloom_enabled,
            egui::Slider::new(&mut settings.bloom_threshold, 0.0..=10.0).text("Bloom threshold"),
        );
        ui.add_enabled(
            settings.bloom_enabled,
            egui::Slider::new(&mut settings.bloom_knee, 0.0..=1.0).text("Bloom knee"),
        );
        ui.checkbox(&mut settings.ssao_enabled, "SSAO");
        ui.add_enabled(
            settings.ssao_enabled,
            egui::Slider::new(&mut settings.ssao_radius, 0.05..=3.0)
                .step_by(0.05)
                .text("SSAO radius"),
        );
        ui.add_enabled(
            settings.ssao_enabled,
            egui::Slider::new(&mut settings.ssao_strength, 0.0..=1.0).text("SSAO strength"),
        );
        ui.checkbox(&mut settings.auto_exposure_enabled, "Auto exposure");
        ui.checkbox(&mut settings.shadows_enabled, "Directional shadows");
        egui::ComboBox::from_label("Shadow filtering")
            .selected_text(match settings.shadow_pcf_samples {
                2 => "2 taps (fastest)",
                4 => "4 taps (faster)",
                8 => "8 taps (balanced)",
                _ => "16 taps (smoothest)",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut settings.shadow_pcf_samples, 2, "2 taps (fastest)");
                ui.selectable_value(&mut settings.shadow_pcf_samples, 4, "4 taps (faster)");
                ui.selectable_value(&mut settings.shadow_pcf_samples, 8, "8 taps (balanced)");
                ui.selectable_value(&mut settings.shadow_pcf_samples, 16, "16 taps (smoothest)");
            });
        ui.checkbox(&mut settings.unlocked_fps, "Unlock FPS (disable VSync)");
        ui.checkbox(
            &mut settings.adaptive_render_scale,
            "Adaptive render resolution",
        );
        ui.checkbox(&mut settings.occlusion_culling, "Occlusion culling");
        ui.checkbox(&mut settings.temporal_upscaling, "Temporal upscaling");
        ui.add_enabled(
            !settings.adaptive_render_scale,
            egui::Slider::new(&mut settings.render_scale, 0.5..=1.0)
                .step_by(0.05)
                .text("Render resolution scale"),
        );
        egui::ComboBox::from_label("Anti-aliasing (MSAA)")
            .selected_text(if settings.msaa_samples == 1 {
                "Off".to_owned()
            } else {
                format!("{}x", settings.msaa_samples)
            })
            .show_ui(ui, |ui| {
                for &sample_count in supported_msaa_samples {
                    let label = if sample_count == 1 {
                        "Off".to_owned()
                    } else {
                        format!("{sample_count}x")
                    };
                    ui.selectable_value(&mut settings.msaa_samples, sample_count, label);
                }
            });
        if ui.button("Reset lighting").clicked() {
            let defaults = RendererSettings::default();
            settings.key_light_yaw_degrees = defaults.key_light_yaw_degrees;
            settings.key_light_elevation_degrees = defaults.key_light_elevation_degrees;
            settings.key_light_intensity = defaults.key_light_intensity;
            settings.fill_light_intensity = defaults.fill_light_intensity;
            settings.environment_intensity = defaults.environment_intensity;
            settings.exposure_ev = defaults.exposure_ev;
            settings.shadows_enabled = defaults.shadows_enabled;
            settings.shadow_pcf_samples = defaults.shadow_pcf_samples;
            settings.debug_view = defaults.debug_view;
            settings.render_scale = defaults.render_scale;
            settings.adaptive_render_scale = defaults.adaptive_render_scale;
            settings.occlusion_culling = defaults.occlusion_culling;
            settings.temporal_upscaling = defaults.temporal_upscaling;
            settings.bloom_enabled = defaults.bloom_enabled;
            settings.bloom_intensity = defaults.bloom_intensity;
            settings.bloom_threshold = defaults.bloom_threshold;
            settings.bloom_knee = defaults.bloom_knee;
            settings.ssao_enabled = defaults.ssao_enabled;
            settings.ssao_radius = defaults.ssao_radius;
            settings.ssao_strength = defaults.ssao_strength;
            settings.auto_exposure_enabled = defaults.auto_exposure_enabled;
            if supported_msaa_samples.contains(&defaults.msaa_samples) {
                settings.msaa_samples = defaults.msaa_samples;
            }
        }
        egui::ComboBox::from_label("Debug view")
            .selected_text(
                [
                    "Lit",
                    "World normals",
                    "Base color",
                    "Roughness / metallic",
                    "Diffuse IBL",
                    "Specular IBL",
                ]
                .get(settings.debug_view as usize)
                .copied()
                .unwrap_or("Lit"),
            )
            .show_ui(ui, |ui| {
                for (index, label) in [
                    "Lit",
                    "World normals",
                    "Base color",
                    "Roughness / metallic",
                    "Diffuse IBL",
                    "Specular IBL",
                ]
                .iter()
                .enumerate()
                {
                    ui.selectable_value(&mut settings.debug_view, index as u32, *label);
                }
            });
    });

    ui.collapsing("Environment & lighting", |ui| {
        ui.label(format!(
            "Active: {} ({} mips)",
            environment_name, environment_mip_count
        ));
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !environment_dialog && !environment_is_loading,
                    egui::Button::new("Browse..."),
                )
                .clicked()
            {
                actions.pick_environment = true;
            }
            if ui
                .add_enabled(!environment_is_loading, egui::Button::new("Load .hdr"))
                .clicked()
            {
                actions.load_environment = true;
            }
        });
        ui.add(
            egui::TextEdit::singleline(environment_path)
                .desired_width(ui.available_width())
                .hint_text("Path to .hdr / .exr environment"),
        );
        if environment_is_loading {
            ui.spinner();
            ui.label("Preparing HDR environment...");
        } else if environment_dialog {
            ui.label("Waiting for file selection...");
        }
        ui.label("Equirectangular .hdr / .exr environment (2:1)");
        if let Some(status) = &status {
            match status {
                Ok(message) => {
                    ui.colored_label(egui::Color32::LIGHT_GREEN, message);
                }
                Err(message) => {
                    ui.colored_label(egui::Color32::LIGHT_RED, message);
                }
            }
        }
    });

    ui.collapsing("Material inspector", |ui| {
        if material_count == 0 {
            ui.label("No materials loaded");
        } else {
            egui::ComboBox::from_label("Material")
                .selected_text(
                    material_labels
                        .get(selected_material)
                        .copied()
                        .unwrap_or(""),
                )
                .show_ui(ui, |ui| {
                    for index in 0..material_count {
                        let label = material_labels.get(index).copied().unwrap_or("");
                        ui.selectable_value(
                            &mut selected_material,
                            index,
                            format!("{index}: {label}"),
                        );
                    }
                });
            ui.add(
                egui::Slider::new(&mut selected_params.roughness, 0.045..=1.0).text("Roughness"),
            );
            ui.add(egui::Slider::new(&mut selected_params.metallic, 0.0..=1.0).text("Metallic"));
            if selected_params.transmission_factor > 0.0 {
                ui.label("Glass material: screen-space refraction; metallic is ignored");
            } else if selected_params.unlit > 0.5 {
                ui.label("Unlit material: PBR controls have no effect");
            }
        }
    });

    *panel.settings = settings;
    *panel.selected_params = selected_params;
    *panel.selected_material = selected_material;
    *panel.profile_capture = profile_capture;
    *panel.profile_status = profile_status;
    actions
}
