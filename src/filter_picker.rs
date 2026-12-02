use crate::{
    book::{FilterTarget, FilterValue},
    filter::{DateGroup, FilterSelection},
    wildcard,
};
use std::{collections::HashSet, ops::Range};

pub struct FilterPicker {
    pub target: FilterTarget,
    pub values: Vec<FilterValue>,
    folded_labels: Vec<String>,
    selected: Vec<bool>,
    selected_count: usize,
    pub had_criterion: bool,
    replacing_condition: bool,
    changed: bool,
    rows: Vec<FilterPickerRow>,
    expanded: HashSet<DateGroup>,
    periods: HashSet<DateGroup>,
    original: Option<FilterSelection>,
    pub search: String,
    search_selection: Option<SearchSelection>,
    pub add_to_filter: bool,
}

struct SearchSelection {
    selected: Vec<bool>,
    count: usize,
}

#[derive(Clone)]
pub enum FilterPickerRow {
    Value(usize),
    Period(DateGroup, Range<usize>),
}

pub const MONTHS: [&str; 12] = [
    "Janeiro",
    "Fevereiro",
    "Março",
    "Abril",
    "Maio",
    "Junho",
    "Julho",
    "Agosto",
    "Setembro",
    "Outubro",
    "Novembro",
    "Dezembro",
];

impl FilterPicker {
    pub fn new(
        target: FilterTarget,
        values: Vec<FilterValue>,
        choices: Option<FilterSelection>,
        had_criterion: bool,
    ) -> Self {
        let replacing_condition = had_criterion && choices.is_none();
        let labels = choices.as_ref().map(|items| {
            items
                .values
                .iter()
                .map(|value| value.to_lowercase())
                .collect::<HashSet<_>>()
        });
        let dates: HashSet<_> = choices
            .iter()
            .flat_map(|selection| selection.dates.iter().copied())
            .collect();
        let folded_labels: Vec<_> = values
            .iter()
            .map(|option| {
                let label = option.label.to_lowercase();
                if let Some(date) = option.date
                    && let DateGroup::Month(_, month) = date.month()
                {
                    return format!("{label} {}", MONTHS[(month - 1) as usize].to_lowercase());
                }
                if label.is_empty() {
                    "(vazias)".into()
                } else {
                    label
                }
            })
            .collect();
        let selected: Vec<_> = values
            .iter()
            .map(|value| {
                labels.as_ref().is_none_or(|labels| {
                    if let Some(date) = value.date
                        && !dates.is_empty()
                    {
                        DateGroup::includes(&dates, date)
                    } else {
                        labels.contains(&value.label.to_lowercase())
                    }
                })
            })
            .collect();
        let selected_count = selected.iter().filter(|selected| **selected).count();
        let mut picker = Self {
            target,
            values,
            folded_labels,
            selected,
            selected_count,
            had_criterion,
            replacing_condition,
            changed: false,
            rows: Vec::new(),
            expanded: Default::default(),
            periods: dates
                .into_iter()
                .filter(|group| !matches!(group, DateGroup::Day(_)))
                .collect(),
            original: choices,
            search: String::new(),
            search_selection: None,
            add_to_filter: false,
        };
        picker.rebuild_rows();
        picker
    }

    pub fn change_search(&mut self) {
        if self.search.is_empty() {
            self.search_selection = None;
            self.add_to_filter = false;
            self.rebuild_rows();
            return;
        }
        let needle = self.search.to_lowercase();
        let pattern = self
            .search
            .contains(['*', '?', '~'])
            .then(|| wildcard::compile(&self.search, false, false).ok())
            .flatten();
        self.rows.clear();
        self.rows.extend(
            self.folded_labels
                .iter()
                .enumerate()
                .filter_map(|(index, label)| {
                    pattern
                        .as_ref()
                        .map_or_else(
                            || label.contains(&needle),
                            |pattern| pattern.is_match(label),
                        )
                        .then_some(FilterPickerRow::Value(index))
                }),
        );
        self.search_selection = Some(SearchSelection {
            selected: vec![true; self.rows.len()],
            count: self.rows.len(),
        });
    }

    fn rebuild_rows(&mut self) {
        self.rows.clear();
        let date_count = self.values.partition_point(|value| value.date.is_some());
        let mut first = 0;
        while first < date_count {
            let year = self.values[first].date.unwrap().year();
            let year_end = first
                + self.values[first..date_count]
                    .partition_point(|value| value.date.unwrap().year() == year);
            self.rows
                .push(FilterPickerRow::Period(year, first..year_end));
            if self.expanded.contains(&year) {
                while first < year_end {
                    let month = self.values[first].date.unwrap().month();
                    let month_end = first
                        + self.values[first..year_end]
                            .partition_point(|value| value.date.unwrap().month() == month);
                    self.rows
                        .push(FilterPickerRow::Period(month, first..month_end));
                    if self.expanded.contains(&month) {
                        self.rows
                            .extend((first..month_end).map(FilterPickerRow::Value));
                    }
                    first = month_end;
                }
            }
            first = year_end;
        }
        self.rows
            .extend((date_count..self.values.len()).map(FilterPickerRow::Value));
    }

    pub fn rows(&self) -> &[FilterPickerRow] {
        &self.rows
    }

    pub fn can_add_to_filter(&self) -> bool {
        self.search_selection.is_some()
            && self
                .original
                .as_ref()
                .is_some_and(|choices| !choices.is_empty())
    }

    pub fn can_apply(&self) -> bool {
        if let Some(search) = &self.search_selection {
            search.count != 0
        } else {
            self.selected_count != 0 && (!self.replacing_condition || self.changed)
        }
    }

    pub fn counts(&self) -> (usize, usize) {
        self.search_selection
            .as_ref()
            .map_or((self.selected_count, self.selected.len()), |search| {
                (search.count, search.selected.len())
            })
    }

    pub fn period_count(&self, span: Range<usize>) -> usize {
        self.selected[span]
            .iter()
            .filter(|checked| **checked)
            .count()
    }

    pub fn expanded(&self, group: DateGroup) -> bool {
        self.expanded.contains(&group)
    }

    pub fn toggle_expansion(&mut self, group: DateGroup) {
        if !self.expanded.remove(&group) {
            self.expanded.insert(group);
        }
        self.rebuild_rows();
    }

    pub fn value_selected(&self, position: usize, index: usize) -> bool {
        self.search_selection
            .as_ref()
            .map_or_else(|| self.selected[index], |search| search.selected[position])
    }

    pub fn set_value(&mut self, position: usize, index: usize, value: bool) {
        let (selected, count) = if let Some(search) = &mut self.search_selection {
            (&mut search.selected[position], &mut search.count)
        } else {
            self.changed |= self.selected[index] != value;
            (&mut self.selected[index], &mut self.selected_count)
        };
        if *selected != value {
            *selected = value;
            if value {
                *count += 1;
            } else {
                *count -= 1;
            }
        }
    }

    pub fn set_matches(&mut self, value: bool) {
        if let Some(search) = &mut self.search_selection {
            search.selected.fill(value);
            search.count = if value { search.selected.len() } else { 0 };
            return;
        }
        let count = if value { self.selected.len() } else { 0 };
        self.changed |= self.selected_count != count || !self.periods.is_empty();
        self.selected.fill(value);
        self.selected_count = count;
        self.periods.clear();
    }

    pub fn set_period(&mut self, group: DateGroup, span: Range<usize>, checked: bool) {
        self.changed = true;
        if checked {
            self.periods.insert(group);
        } else {
            self.periods.remove(&group);
        }
        self.selected[span].fill(checked);
        self.selected_count = self.selected.iter().filter(|selected| **selected).count();
    }

    pub fn into_choices(mut self) -> (FilterTarget, FilterSelection) {
        if let Some(search) = self.search_selection.take() {
            let mut choices = if self.add_to_filter {
                self.original.take().unwrap_or_default()
            } else {
                FilterSelection::default()
            };
            let mut labels: HashSet<_> = choices
                .values
                .iter()
                .map(|label| label.to_lowercase())
                .collect();
            let mut dates: HashSet<_> = choices.dates.iter().copied().collect();
            for (row, checked) in self.rows.iter().zip(search.selected) {
                if let (FilterPickerRow::Value(index), true) = (row, checked) {
                    let value = &mut self.values[*index];
                    if let Some(date) = value.date {
                        if !DateGroup::includes(&dates, date) {
                            let day = DateGroup::Day(date);
                            if self.add_to_filter {
                                dates.insert(day);
                            }
                            choices.dates.push(day);
                        }
                    } else if !self.add_to_filter || labels.insert(value.label.to_lowercase()) {
                        choices.values.push(std::mem::take(&mut value.label));
                    }
                }
            }
            return (self.target, choices);
        }
        if !self.changed
            && let Some(original) = self.original
        {
            return (self.target, original);
        }
        for (value, selected) in self.values.iter().zip(&self.selected) {
            if !selected && let Some(date) = value.date {
                self.periods.remove(&date.year());
                self.periods.remove(&date.month());
            }
        }
        if self.selected_count == self.values.len() && self.periods.is_empty() {
            return (self.target, FilterSelection::default());
        }
        let mut choices = FilterSelection::default();
        choices.dates.extend(self.periods.iter().copied().filter(|group| {
            !matches!(group, DateGroup::Month(year, _) if self.periods.contains(&DateGroup::Year(*year)))
        }));
        for (value, selected) in self.values.into_iter().zip(self.selected) {
            if selected {
                if let Some(date) = value.date {
                    if !DateGroup::includes(&self.periods, date) {
                        choices.dates.push(DateGroup::Day(date));
                    }
                } else {
                    choices.values.push(value.label);
                }
            }
        }
        (self.target, choices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searching_restores_the_original_date_group_and_merges_new_days() {
        let mut book = crate::book::blank();
        book.paste_text(0, (1, 1), "Data\n05/01/2026\n06/02/2026")
            .unwrap();
        let target = book.filter_target(0, 1, 1).unwrap();
        let january = DateGroup::Month(2026, 1);
        let make_picker = || {
            let (values, _) = book.list_filter_choices(&target).unwrap();
            let original = FilterSelection {
                dates: vec![january],
                ..Default::default()
            };
            FilterPicker::new(target.clone(), values, Some(original), true)
        };
        let mut picker = make_picker();
        picker.search = "fev*".into();
        picker.change_search();
        assert_eq!(picker.counts(), (1, 1));
        picker.set_matches(false);
        assert!(!picker.can_apply());
        picker.search.clear();
        picker.change_search();
        assert_eq!(picker.into_choices().1.dates, [january]);

        let mut picker = make_picker();
        picker.search = "spurious".into();
        picker.change_search();
        assert!(!picker.can_apply());
        picker.search = "6/02/*".into();
        picker.change_search();
        assert!(picker.can_add_to_filter());
        picker.add_to_filter = true;
        let february = DateGroup::new(2026, Some(2), Some(6)).unwrap();
        assert_eq!(picker.into_choices().1.dates, [january, february]);
    }
}
