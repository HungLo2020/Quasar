//! The selection model without any widget.
use quasar_ui::Modifiers;
use quasar_ui::selection::*;

fn ids<Id: Clone + Ord>(selection: &Selection<Id>) -> Vec<Id> {
    selection.iter().cloned().collect()
}

/// Rows of which some can't be selected.
struct Some5(Vec<u32>, Vec<u32>);

impl ShownRows<u32> for Some5 {
    fn count(&self) -> usize {
        self.0.len()
    }
    fn id(&self, row: usize) -> &u32 {
        &self.0[row]
    }
    fn selectable(&self, row: usize) -> bool {
        !self.1.contains(&self.0[row])
    }
    fn row_of(&self, id: &u32) -> Option<usize> {
        self.0.row_of(id)
    }
}

#[test]
fn clicks_toggle_and_select_ranges() {
    let rows = [1, 2, 3, 4, 5];
    let mut s = Selection::multiple();
    assert!(s.click(&rows[..], 1, SelectHow::Only));
    assert!(!s.click(&rows[..], 1, SelectHow::Only), "nothing changed");
    assert!(s.click(&rows[..], 3, SelectHow::Range));
    assert_eq!(ids(&s), [2, 3, 4]);
    // The range turns about its anchor.
    assert!(s.click(&rows[..], 0, SelectHow::Range));
    assert_eq!(ids(&s), [1, 2]);
    assert!(s.click(&rows[..], 4, SelectHow::Toggle));
    assert_eq!(ids(&s), [1, 2, 5]);
    assert!(s.click(&rows[..], 3, SelectHow::AddRange));
    assert_eq!(ids(&s), [1, 2, 4, 5]);
    assert!(s.click(&rows[..], 0, SelectHow::Toggle));
    assert_eq!((ids(&s), s.main()), (vec![2, 4, 5], Some(&2)));
    assert!(!s.click(&rows[..], 9, SelectHow::Only), "no such row");
    assert!(s.select_all(&rows[..]) && s.len() == 5);
    assert!(s.clear() && s.is_empty());
}

#[test]
fn one_of_a_single_selection() {
    let rows = ["a", "b", "c"];
    let mut s = Selection::single();
    s.click(&rows[..], 0, SelectHow::Only);
    s.click(&rows[..], 2, SelectHow::Range);
    assert_eq!(ids(&s), ["c"]);
    s.click(&rows[..], 1, SelectHow::Toggle);
    assert_eq!(ids(&s), ["b"]);
    assert!(s.click(&rows[..], 1, SelectHow::Toggle) && s.is_empty());
    assert!(!s.select_all(&rows[..]));
    s.set_mode(SelectionMode::Multiple);
    s.set(["a", "b", "c"]);
    assert!(s.set_mode(SelectionMode::Single));
    assert_eq!(ids(&s), ["c"]);
}

#[test]
fn filtering_sorting_and_removing_keep_what_was_chosen() {
    let mut s = Selection::multiple();
    s.click(&[1, 2, 3, 4, 5][..], 1, SelectHow::Only);
    s.click(&[1, 2, 3, 4, 5][..], 3, SelectHow::Toggle);
    // Sorted the other way: the range is what the person sees.
    s.click(&[5, 4, 3, 2, 1][..], 3, SelectHow::Range);
    assert_eq!(ids(&s), [2, 3, 4]);
    // Filtered: the anchor 4 is not shown, so the range starts at the cursor.
    s.click(&[1, 2, 3, 5][..], 3, SelectHow::Range);
    assert_eq!(ids(&s), [2, 3, 5]);
    assert!(s.retain(|id| *id != 5));
    assert_eq!(
        (ids(&s), s.cursor(), s.anchor()),
        (vec![2, 3], None, Some(&2))
    );
    assert!(!s.retain(|_| true));
}

#[test]
fn steps_pass_over_disabled_rows() {
    let rows = Some5(vec![1, 2, 3, 4, 5], vec![1, 3, 5]);
    let mut s = Selection::multiple();
    let mut go = |to, how| {
        s.step(&rows, to, 2, how);
        s.cursor().copied()
    };
    assert_eq!(go(RowMove::By(1), SelectHow::Only), Some(2));
    assert_eq!(go(RowMove::By(1), SelectHow::Only), Some(4));
    assert_eq!(
        go(RowMove::By(1), SelectHow::Only),
        Some(4),
        "5 is disabled"
    );
    assert_eq!(go(RowMove::First, SelectHow::Only), Some(2));
    assert_eq!(go(RowMove::Last, SelectHow::Range), Some(4));
    assert_eq!(ids(&s), [2, 4], "3 is not in the range");
    s.select_all(&rows);
    assert_eq!(ids(&s), [2, 4]);
    let none = Some5(vec![1], vec![1]);
    assert!(!s.step(&none, RowMove::By(1), 1, SelectHow::Only));
    let empty: [u32; 0] = [];
    assert!(!s.step(&empty[..], RowMove::Last, 1, SelectHow::Only));
}

#[test]
fn modifier_keys_can_be_others() {
    let keys = SelectKeys::default();
    assert_eq!(keys.how(Modifiers::SUPER), SelectHow::Toggle, "Command");
    let both = Modifiers::CONTROL | Modifiers::SHIFT;
    assert_eq!(keys.how(both), SelectHow::AddRange);
    assert_eq!(keys.how_to_move(Modifiers::CONTROL), SelectHow::Move);
    let keys = SelectKeys {
        toggle: Modifiers::ALT,
        range: Modifiers::NONE,
    };
    assert_eq!(keys.how(Modifiers::ALT), SelectHow::Toggle);
    assert_eq!(keys.how(both), SelectHow::Only);
}

#[test]
fn a_hundred_thousand_rows() {
    let rows: Vec<u32> = (0..100_000).collect();
    let mut s = Selection::multiple();
    s.click(&rows[..], 10, SelectHow::Only);
    s.click(&rows[..], 99_999, SelectHow::Range);
    assert_eq!(s.len(), 99_990);
    s.select_all(&rows[..]);
    assert_eq!(s.len(), 100_000);
}
