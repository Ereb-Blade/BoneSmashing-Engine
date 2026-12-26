use std::time::{Duration, Instant};

use crate::camera::Camera;
use crate::editor::{DebugUi, EditorCommand, SceneCommand};
use crate::engine::Engine;
use crate::input::Input;
use crate::renderer::state::{RenderTimings, Renderer};
use crate::scene::World;

use super::gameplay_demo::{GAMEPLAY_PLAYER_GROUP_NAME, GameplayDemo};
use super::{SceneCommandOutcome, apply_scene_command};

pub(super) fn handle_scene_save_request(
    engine: &mut Engine,
    renderer: &Renderer,
    debug_ui: &mut DebugUi,
) {
    if let Some(path) = debug_ui.take_scene_save_request() {
        let result = (|| {
            let material_params = engine
                .world()
                .objects()
                .iter()
                .map(|object| {
                    renderer
                        .material_params(object.material_id.0)
                        .ok_or_else(|| {
                            format!("Object '{}' references a missing material", object.name)
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            engine.save_world_scene(
                &path,
                renderer.settings(),
                renderer.environment_path(),
                &material_params,
            )?;
            Ok(format!("Saved scene to {}", path.display()))
        })();
        debug_ui.scene_save_finished(path, result);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_editor_commands(
    editor_commands: Vec<EditorCommand>,
    renderer: &mut Renderer,
    engine: &mut Engine,
    debug_ui: &mut DebugUi,
    input: &Input,
    play_mode_snapshot: &mut Option<(World, Camera)>,
    pending_animation_cpu_time: &mut Duration,
    pending_world_update_cpu_time: &mut Duration,
    timings: RenderTimings,
) {
    for command in editor_commands {
        match command {
            EditorCommand::ApplyState(state) => {
                renderer.apply_state_snapshot(state);
            }
            EditorCommand::LoadEnvironment(path) => {
                let result = match path {
                    Some(path) => renderer.begin_environment_load(path),
                    None => renderer.begin_default_environment_load(),
                };
                debug_ui.environment_load_started(result);
            }
            EditorCommand::StartProfileCapture => {
                let profile_snapshot = renderer.profile_snapshot(engine.camera(), engine.world());
                debug_ui.start_profile_capture(
                    engine.camera(),
                    profile_snapshot,
                    engine.world(),
                    timings,
                );
            }
            EditorCommand::EnterPlayMode => {
                *play_mode_snapshot = Some((engine.world().clone(), *engine.camera()));
                debug_ui.clear_editor_selection();
                debug_ui.clear_trigger_event_log();
                let has_gameplay_group = engine.world().model_group_ids().iter().any(|group_id| {
                    engine
                        .world()
                        .model_group(*group_id)
                        .is_some_and(|group| group.name == GAMEPLAY_PLAYER_GROUP_NAME)
                });

                if has_gameplay_group {
                    match GameplayDemo::from_loaded_scene(engine.world_mut()) {
                        Ok(gameplay_demo) => {
                            engine.set_frame_simulation(Box::new(gameplay_demo));
                        }
                        Err(error) => {
                            *play_mode_snapshot = None;
                            debug_ui.set_scene_status(Err(error));
                            continue;
                        }
                    }
                }
                engine.world_mut().initialize_trigger_actions();
                engine.enter_play_mode();
                debug_ui.set_scene_status(Ok("Play mode started".to_owned()));
            }
            EditorCommand::PausePlayMode => {
                engine.pause();
            }
            EditorCommand::ResumePlayMode => {
                engine.resume();
            }
            EditorCommand::StepPlayMode => {
                if engine.simulation_mode() == crate::engine::SimulationMode::Paused {
                    let step_started = Instant::now();
                    let animation_cpu_time = engine.step_simulation_timed(input);
                    *pending_animation_cpu_time += animation_cpu_time;
                    *pending_world_update_cpu_time +=
                        step_started.elapsed().saturating_sub(animation_cpu_time);
                }
            }
            EditorCommand::StopPlayMode => {
                if let Some((world, camera)) = play_mode_snapshot.take() {
                    engine.replace_world(world);
                    engine.set_camera(camera);
                }
                debug_ui.clear_editor_selection();
                debug_ui.clear_trigger_event_log();
                engine.clear_frame_simulation();
                engine.stop_play_mode();
            }
            EditorCommand::Scene(command) => {
                let previous_world = if matches!(
                    &command,
                    SceneCommand::SetLocalLights(_)
                        | SceneCommand::SetTransform(_, _)
                        | SceneCommand::SetAnimationTime(_, _)
                        | SceneCommand::RestoreWorld(_)
                ) {
                    None
                } else {
                    Some(engine.world().clone())
                };
                match apply_scene_command(engine.world_mut(), command) {
                    Ok(SceneCommandOutcome::Applied(selection)) => {
                        debug_ui.scene_command_applied(
                            previous_world
                                .expect("undoable scene commands must capture prior world"),
                            renderer.state_snapshot(),
                            selection,
                        );
                    }
                    Ok(SceneCommandOutcome::AppliedPreservingSelection) => {
                        debug_ui.scene_edit_applied(
                            previous_world.expect("undoable scene edits must capture prior world"),
                            renderer.state_snapshot(),
                        );
                    }
                    Ok(SceneCommandOutcome::AppliedPreservingSelectionWithoutUndo) => {
                        debug_ui.scene_transform_applied();
                    }
                    Ok(SceneCommandOutcome::AppliedRuntimeOnly) => {}
                    Ok(SceneCommandOutcome::AppliedWithoutUndo) => {
                        debug_ui.mark_scene_dirty();
                    }
                    Ok(SceneCommandOutcome::NoChange) => {}
                    Err(error) => debug_ui.set_scene_status(Err(error)),
                }
            }
        }
    }
}
