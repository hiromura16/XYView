use std::collections::{BTreeSet, HashSet};

#[cfg(test)]
use egui_tiles::TileId;
use egui_tiles::{Container, Linear, LinearDir, Tile, Tiles, Tree};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub(crate) enum Pane {
    Gallery,
    Navigation,
    Preview,
    Information,
    Histogram,
    Marks,
}

impl Pane {
    const ALL: [Self; 6] = [
        Self::Gallery,
        Self::Navigation,
        Self::Preview,
        Self::Information,
        Self::Histogram,
        Self::Marks,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Gallery => "一覧",
            Self::Navigation => "ナビゲーション",
            Self::Preview => "プレビュー",
            Self::Information => "ファイル情報",
            Self::Histogram => "ヒストグラム",
            Self::Marks => "評価・カテゴリ・メモ",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct VisiblePanes([bool; Pane::ALL.len()]);

impl VisiblePanes {
    pub(crate) fn contains(self, pane: Pane) -> bool {
        self.0[pane as usize]
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct PanelLayout {
    pub(crate) tree: Tree<Pane>,
}

impl Default for PanelLayout {
    fn default() -> Self {
        let mut tiles = Tiles::default();
        let navigation = tiles.insert_pane(Pane::Navigation);
        let gallery = tiles.insert_pane(Pane::Gallery);
        let preview = tiles.insert_pane(Pane::Preview);
        let information = tiles.insert_pane(Pane::Information);
        let histogram = tiles.insert_pane(Pane::Histogram);
        let marks = tiles.insert_pane(Pane::Marks);
        let inspection = tiles.insert_tab_tile(vec![information, histogram, marks]);
        let right = tiles.insert_container(Linear::new_binary(
            LinearDir::Vertical,
            [preview, inspection],
            0.46,
        ));
        let mut columns = Linear::new(LinearDir::Horizontal, vec![navigation, gallery, right]);
        columns.shares[navigation] = 0.19;
        columns.shares[gallery] = 0.54;
        columns.shares[right] = 0.27;
        let root = tiles.insert_container(columns);
        Self {
            tree: Tree::new(eframe::egui::Id::unique("XYView dock layout"), root, tiles),
        }
    }
}

impl PanelLayout {
    pub(crate) fn valid_or_default(saved: Option<&Self>) -> Self {
        saved
            .filter(|layout| layout.is_valid())
            .cloned()
            .unwrap_or_default()
    }

    fn is_valid(&self) -> bool {
        let Some(root) = self.tree.root() else {
            return false;
        };
        let mut pending = vec![root];
        let mut visited = HashSet::new();
        let mut panes = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id) || visited.len() > 64 {
                return false;
            }
            match self.tree.tiles.get(id) {
                Some(Tile::Pane(pane)) if panes.insert(*pane) => {}
                Some(Tile::Container(container)) => {
                    if let Container::Linear(linear) = container
                        && linear
                            .shares
                            .iter()
                            .any(|(_, share)| !share.is_finite() || *share <= 0.0)
                    {
                        return false;
                    }
                    pending.extend(container.children());
                }
                _ => return false,
            }
        }
        panes.len() == Pane::ALL.len() && visited.len() == self.tree.tiles.iter().count()
    }

    pub(crate) fn set_visibility(&mut self, enabled: impl Fn(Pane) -> bool) {
        let panes: Vec<_> = self
            .tree
            .tiles
            .iter()
            .filter_map(|(&tile, item)| match item {
                Tile::Pane(pane) => Some((tile, *pane)),
                Tile::Container(_) => None,
            })
            .collect();
        for (tile, pane) in panes {
            self.tree.set_visible(tile, enabled(pane));
        }
    }

    pub(crate) fn activate(&mut self, pane: Pane) -> bool {
        self.tree
            .make_active(|_, item| matches!(item, Tile::Pane(candidate) if *candidate == pane))
    }

    pub(crate) fn active(&self) -> VisiblePanes {
        let mut visible = VisiblePanes::default();
        for tile in self.tree.active_tiles() {
            if let Some(Tile::Pane(pane)) = self.tree.tiles.get(tile) {
                visible.0[*pane as usize] = true;
            }
        }
        visible
    }

    #[cfg(test)]
    pub(crate) fn tile(&self, pane: Pane) -> TileId {
        self.tree
            .tiles
            .iter()
            .find_map(|(&id, item)| {
                matches!(item, Tile::Pane(candidate) if *candidate == pane).then_some(id)
            })
            .unwrap()
    }
}
