use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq)]
pub struct ModelAnimationClip {
    pub name: String,
    pub duration: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationKeyboardControl {
    pub enabled: bool,
    pub idle_clip_index: usize,
    pub walk_clip_index: usize,
    pub run_clip_index: usize,
}

impl AnimationKeyboardControl {
    pub fn for_clips(clips: &[ModelAnimationClip]) -> Self {
        let find_named = |names: &[&str]| {
            clips.iter().position(|clip| {
                names
                    .iter()
                    .any(|name| clip.name.eq_ignore_ascii_case(name))
            })
        };
        let idle_clip_index = find_named(&["Survey", "Idle", "Stand", "Standing"]).unwrap_or(0);
        let walk_fallback = (0..clips.len())
            .find(|index| *index != idle_clip_index)
            .unwrap_or(idle_clip_index);
        let walk_clip_index = find_named(&["Walk", "Walking"]).unwrap_or(walk_fallback);
        let run_fallback = (0..clips.len())
            .find(|index| *index != idle_clip_index && *index != walk_clip_index)
            .unwrap_or(walk_clip_index);
        let run_clip_index = find_named(&["Run", "Running"]).unwrap_or(run_fallback);
        Self {
            enabled: false,
            idle_clip_index,
            walk_clip_index,
            run_clip_index,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelAnimationTransition {
    pub from_clip_index: usize,
    pub from_time: f32,
    pub elapsed: f32,
    pub duration: f32,
}

impl ModelAnimationTransition {
    pub fn progress(self) -> f32 {
        if self.duration > 0.0 {
            (self.elapsed / self.duration).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }
}

pub const DEFAULT_ANIMATION_CROSSFADE_SECONDS: f32 = 0.35;
pub const MAX_ANIMATION_CROSSFADE_SECONDS: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelAnimationPlayback {
    pub clip_index: usize,
    pub time: f32,
    pub speed: f32,
    pub looping: bool,
    pub playing: bool,
    pub crossfade_duration: f32,
    pub keyboard_control: AnimationKeyboardControl,
    pub transition: Option<ModelAnimationTransition>,
}

impl Default for ModelAnimationPlayback {
    fn default() -> Self {
        Self {
            clip_index: 0,
            time: 0.0,
            speed: 1.0,
            looping: true,
            playing: false,
            crossfade_duration: DEFAULT_ANIMATION_CROSSFADE_SECONDS,
            keyboard_control: AnimationKeyboardControl::default(),
            transition: None,
        }
    }
}

impl ModelAnimationPlayback {
    pub fn switch_to_clip(&mut self, clip_index: usize) -> bool {
        if self.clip_index == clip_index || self.transition.is_some() {
            return false;
        }
        let from_clip_index = self.clip_index;
        let from_time = self.time;
        self.clip_index = clip_index;
        self.time = 0.0;
        self.transition = (self.crossfade_duration > 0.0).then_some(ModelAnimationTransition {
            from_clip_index,
            from_time,
            elapsed: 0.0,
            duration: self.crossfade_duration,
        });
        true
    }
}
