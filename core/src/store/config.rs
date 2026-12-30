use crate::api::model::Preset;

/// Index of a preset by its stable id, if it still exists.
pub fn preset_index(presets: &[Preset], id: &str) -> Option<usize> {
    presets.iter().position(|preset| preset.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_index_finds_by_id() {
        let presets = vec![
            Preset { id: "a".to_owned(), ..Preset::default() },
            Preset { id: "b".to_owned(), ..Preset::default() },
        ];
        assert_eq!(preset_index(&presets, "b"), Some(1));
        assert_eq!(preset_index(&presets, "gone"), None);
    }
}
