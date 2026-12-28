//! The sounds of the packs, in memory.
//!
//! A sound is the file `sounds/<name>.wav` of a pack, or several of them, `<name>_1.wav` and so
//! on, of which one is picked each time. The names are `step_`, `break_` and `place_` followed by
//! the material, and `splash`, `drip`, `click`, `water` and `cave`. The last pack that has a
//! sound provides all of its variants. A sound that no pack has is silent.

use std::collections::HashMap;
use std::fs::File;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use kira::sound::static_sound::{StaticSoundData, StaticSoundSettings};
use outcrop_content::Material;

use crate::wav::{self, MAX_BYTES};
use crate::{Loop, SoundId};

/// The most variants of one sound that are read.
const MAX_VARIANTS: usize = 8;

/// The materials that can be heard: all but [`Material::None`].
const MATERIALS: [Material; 10] = [
    Material::Stone,
    Material::Dirt,
    Material::Grass,
    Material::Sand,
    Material::Gravel,
    Material::Wood,
    Material::Leaves,
    Material::Glass,
    Material::Snow,
    Material::Water,
];

fn material_name(material: Material) -> Option<&'static str> {
    Some(match material {
        Material::None => return None,
        Material::Stone => "stone",
        Material::Dirt => "dirt",
        Material::Grass => "grass",
        Material::Sand => "sand",
        Material::Gravel => "gravel",
        Material::Wood => "wood",
        Material::Leaves => "leaves",
        Material::Glass => "glass",
        Material::Snow => "snow",
        Material::Water => "water",
    })
}

fn all_sounds() -> impl Iterator<Item = SoundId> {
    let of = |material| {
        [
            SoundId::Step(material),
            SoundId::Break(material),
            SoundId::Place(material),
        ]
    };
    MATERIALS
        .into_iter()
        .flat_map(of)
        .chain([SoundId::Splash, SoundId::Drip, SoundId::Click])
}

fn name(id: SoundId) -> Option<String> {
    let of = |kind: &str, material| Some(format!("{kind}_{}", material_name(material)?));
    match id {
        SoundId::Step(material) => of("step", material),
        SoundId::Break(material) => of("break", material),
        SoundId::Place(material) => of("place", material),
        SoundId::Splash => Some("splash".into()),
        SoundId::Drip => Some("drip".into()),
        SoundId::Click => Some("click".into()),
    }
}

fn loop_name(which: Loop) -> &'static str {
    match which {
        Loop::Water => "water",
        Loop::Cave => "cave",
    }
}

#[derive(Default)]
pub struct Bank {
    sounds: HashMap<SoundId, Vec<StaticSoundData>>,
    /// In the order of [`Loop::ALL`].
    loops: [Option<StaticSoundData>; Loop::ALL.len()],
}

impl Bank {
    /// Reads all sounds. What cannot be read is left out, with a warning.
    pub fn load(packs: &[PathBuf]) -> Self {
        let sounds = all_sounds()
            .filter_map(|id| Some((id, variants(packs, &name(id)?))))
            .filter(|(_, variants)| !variants.is_empty())
            .collect();
        let loops = Loop::ALL.map(|which| variants(packs, loop_name(which)).into_iter().next());
        let bank = Self { sounds, loops };
        if !packs.is_empty() {
            let missing = all_sounds().filter(|id| bank.variants(*id).is_empty());
            let missing = missing.count() + bank.loops.iter().filter(|l| l.is_none()).count();
            if missing > 0 {
                tracing::warn!(missing, "some sounds are in no pack, and are silent");
            }
        }
        bank
    }

    /// Empty if the sound is in no pack.
    pub fn variants(&self, id: SoundId) -> &[StaticSoundData] {
        self.sounds.get(&id).map_or(&[], Vec::as_slice)
    }

    pub fn looped(&self, which: Loop) -> Option<&StaticSoundData> {
        self.loops[which as usize].as_ref()
    }
}

/// The files of the sound `name` in the last pack that has any.
fn variants(packs: &[PathBuf], name: &str) -> Vec<StaticSoundData> {
    for pack in packs.iter().rev() {
        let folder = pack.join("sounds");
        let numbered = (1..=MAX_VARIANTS)
            .map_while(|n| read(&folder.join(format!("{name}_{n}.wav"))))
            .flatten();
        let mut found: Vec<_> = numbered.collect();
        if found.is_empty() {
            found.extend(read(&folder.join(format!("{name}.wav"))).flatten());
        }
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

/// `None` if there is no such file, `Some(None)` if it is no good.
fn read(path: &Path) -> Option<Option<StaticSoundData>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), "cannot open a sound: {error}");
            return Some(None);
        }
    };
    let mut bytes = Vec::new();
    if let Err(error) = file.take(MAX_BYTES + 1).read_to_end(&mut bytes) {
        tracing::warn!(path = %path.display(), "cannot read a sound: {error}");
        return Some(None);
    }
    if bytes.len() as u64 > MAX_BYTES {
        tracing::warn!(path = %path.display(), "a sound of more than {MAX_BYTES} bytes");
        return Some(None);
    }
    Some(match wav::decode(&bytes) {
        Ok((sample_rate, frames)) => Some(StaticSoundData {
            sample_rate,
            frames,
            settings: StaticSoundSettings::new(),
            slice: None,
        }),
        Err(error) => {
            tracing::warn!(path = %path.display(), "not a sound: {error}");
            None
        }
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    pub fn base_pack() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/base")
    }

    #[test]
    fn the_base_pack_has_every_sound_three_times_over() {
        let bank = Bank::load(&[base_pack()]);
        for id in all_sounds() {
            let expected = if id == SoundId::Click { 1 } else { 3 };
            assert_eq!(bank.variants(id).len(), expected, "{id:?}");
        }
        assert!(
            Loop::ALL
                .into_iter()
                .all(|which| bank.looped(which).is_some())
        );
        assert!(bank.variants(SoundId::Step(Material::None)).is_empty());
    }

    #[test]
    fn the_last_pack_that_has_a_sound_wins_and_bad_files_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let sounds = dir.path().join("sounds");
        fs::create_dir(&sounds).unwrap();
        let original = base_pack().join("sounds/drip_1.wav");
        fs::copy(&original, sounds.join("click.wav")).unwrap();
        fs::write(sounds.join("splash_1.wav"), b"noise").unwrap();
        fs::copy(&original, sounds.join("splash_2.wav")).unwrap();
        fs::write(sounds.join("water.wav"), vec![0; MAX_BYTES as usize + 1]).unwrap();

        let base = Bank::load(&[base_pack()]);
        let bank = Bank::load(&[base_pack(), dir.path().to_owned()]);
        let frames = |bank: &Bank, id| bank.variants(id)[0].frames.len();
        assert_eq!(frames(&bank, SoundId::Click), frames(&base, SoundId::Drip));
        assert_eq!(bank.variants(SoundId::Splash).len(), 1);
        assert_eq!(bank.variants(SoundId::Drip).len(), 3);
        // The pack's own water is no good, so the one before it is heard.
        assert!(bank.looped(Loop::Water) == base.looped(Loop::Water));

        let nothing = Bank::load(&[PathBuf::from("no/such/pack")]);
        assert!(nothing.variants(SoundId::Click).is_empty());
    }
}
