use ratatui::layout::{Constraint, Direction, Layout, Rect};

pub(crate) fn list_layout(area: Rect) -> [Rect; 4] {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);
    [chunks[0], chunks[1], chunks[2], chunks[3]]
}

pub(crate) fn view_layout(area: Rect) -> [Rect; 3] {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);
    [chunks[0], chunks[1], chunks[2]]
}

pub(crate) fn block_inner(area: Rect) -> Option<Rect> {
    if area.width <= 2 || area.height <= 2 {
        None
    } else {
        Some(Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width - 2,
            height: area.height - 2,
        })
    }
}

pub(crate) fn rect_contains(rect: Rect, column: u16, row: u16) -> bool {
    let within_x = column >= rect.x && column < rect.x.saturating_add(rect.width);
    let within_y = row >= rect.y && row < rect.y.saturating_add(rect.height);
    within_x && within_y
}

pub(crate) fn list_visible_height(total_height: u16) -> usize {
    usize::from(total_height.saturating_sub(4).max(1))
}

pub(crate) fn view_visible_height(total_height: u16) -> usize {
    usize::from(total_height.saturating_sub(4).max(1))
}

pub(crate) fn wide_modal_area(area: Rect) -> Rect {
    let horizontal_margin = match area.width {
        0..=100 => 1,
        101..=140 => std::cmp::max(1, area.width / 30),
        141..=180 => std::cmp::max(1, area.width / 18),
        _ => std::cmp::max(1, area.width / 10),
    };

    let width = std::cmp::max(
        area.width
            .saturating_sub(horizontal_margin.saturating_mul(2)),
        1,
    );
    let height = std::cmp::max(1, area.height.saturating_mul(2) / 3);

    Rect {
        x: area.x.saturating_add(horizontal_margin),
        y: area.y.saturating_add(area.height / 6),
        width,
        height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_inner_preserves_parent_origin() {
        let inner = block_inner(Rect {
            x: 10,
            y: 20,
            width: 8,
            height: 6,
        });

        assert_eq!(
            inner,
            Some(Rect {
                x: 11,
                y: 21,
                width: 6,
                height: 4
            })
        );
    }

    #[test]
    fn block_inner_rejects_tiny_rectangles() {
        assert_eq!(
            block_inner(Rect {
                x: 5,
                y: 5,
                width: 2,
                height: 10
            }),
            None
        );
    }

    #[test]
    fn rect_contains_respects_parent_origin() {
        let rect = Rect {
            x: 10,
            y: 20,
            width: 5,
            height: 3,
        };

        assert!(rect_contains(rect, 10, 20));
        assert!(rect_contains(rect, 14, 22));
        assert!(!rect_contains(rect, 15, 22));
        assert!(!rect_contains(rect, 14, 23));
    }

    #[test]
    fn wide_modal_area_is_relative_to_parent_origin() {
        let modal = wide_modal_area(Rect {
            x: 10,
            y: 20,
            width: 120,
            height: 60,
        });

        assert_eq!(
            modal,
            Rect {
                x: 14,
                y: 30,
                width: 112,
                height: 40
            }
        );
    }
}
