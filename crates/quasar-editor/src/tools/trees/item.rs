//! Behaviour trees as they are changed: the JSON of each node apart from what is
//! in it.
use serde_json::{Map, Value, json};

/// What can be in a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inside {
    Nothing,
    /// A list under `of`.
    Many,
    /// One, under this name.
    One(&'static str),
}

pub fn inside(kind: &str) -> Inside {
    match kind {
        "sequence" | "selector" | "parallel" | "utility" => Inside::Many,
        "not" | "try" | "repeat" | "time_limit" | "cooldown" => Inside::One("of"),
        "when" | "choice" => Inside::One("then"),
        _ => Inside::Nothing,
    }
}

/// A node and what is in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Its number in the file that was read. New ones have none of their own
    /// until [`Item::add`] gives them one.
    pub id: usize,
    /// `choice` for what is directly in a utility node.
    pub kind: String,
    /// The JSON without `kind` and what is in it.
    pub fields: Map<String, Value>,
    pub children: Vec<Item>,
}

impl Item {
    pub fn read(tree: &Value) -> Self {
        fn walk(value: &Value, kind: Option<&str>, next: &mut usize) -> Item {
            let kind = kind.or_else(|| value["kind"].as_str()).unwrap_or("do");
            let mut item = Item {
                id: *next,
                kind: kind.to_owned(),
                fields: value.as_object().cloned().unwrap_or_default(),
                children: Vec::new(),
            };
            *next += 1;
            item.fields.remove("kind");
            let mut add = |value: &Value, kind| item.children.push(walk(value, kind, next));
            match inside(kind) {
                Inside::Nothing => {}
                Inside::Many => {
                    let kind = (kind == "utility").then_some("choice");
                    let all = value["of"].as_array().into_iter().flatten();
                    all.for_each(|v| add(v, kind));
                    item.fields.remove("of");
                }
                Inside::One(key) => {
                    if !value[key].is_null() {
                        add(&value[key], None);
                    }
                    item.fields.remove(key);
                }
            }
            item
        }
        walk(tree, None, &mut 0)
    }

    pub fn write(&self) -> Value {
        let mut out = self.fields.clone();
        if self.kind != "choice" {
            out.insert("kind".into(), json!(self.kind));
        }
        match inside(&self.kind) {
            Inside::Nothing => {}
            Inside::Many => {
                let all = self.children.iter().map(Item::write).collect();
                out.insert("of".into(), Value::Array(all));
            }
            Inside::One(key) => {
                let one = self.children.first().map(Item::write);
                // All but a `when` have to have something in them.
                let empty = || json!({"kind": "sequence", "of": []});
                let one = one.or_else(|| (self.kind != "when").then(empty));
                if let Some(one) = one {
                    out.insert(key.into(), one);
                }
            }
        }
        Value::Object(out)
    }

    /// Calls `f` for each node from the top down, with how deep it lies.
    pub fn each(&self, depth: usize, f: &mut impl FnMut(&Item, usize)) {
        f(self, depth);
        self.children.iter().for_each(|c| c.each(depth + 1, f));
    }

    pub fn count(&self) -> usize {
        1 + self.children.iter().map(Item::count).sum::<usize>()
    }

    /// Which one from the top down the node with this ID is now.
    pub fn place(&self, id: usize) -> Option<usize> {
        let (mut place, mut found) = (0, None);
        self.each(0, &mut |item, _| {
            if item.id == id && found.is_none() {
                found = Some(place);
            }
            place += 1;
        });
        found
    }

    pub fn get(&self, id: usize) -> Option<&Item> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.get(id))
    }

    pub fn find(&mut self, id: usize) -> Option<&mut Item> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter_mut().find_map(|c| c.find(id))
    }

    /// The node that this one is directly in, and which one there.
    fn parent(&mut self, id: usize) -> Option<(&mut Item, usize)> {
        if let Some(at) = self.children.iter().position(|c| c.id == id) {
            return Some((self, at));
        }
        self.children.iter_mut().find_map(|c| c.parent(id))
    }

    fn new(kind: &str, id: usize, children: Vec<Item>) -> Self {
        Self {
            id,
            kind: kind.to_owned(),
            fields: Map::new(),
            children,
        }
    }

    /// IDs that nothing in the tree has begin here.
    fn free(&self) -> usize {
        let mut free = 0;
        self.each(0, &mut |item, _| free = free.max(item.id + 1));
        free
    }

    fn number(&mut self, next: &mut usize) {
        self.id = *next;
        *next += 1;
        self.children.iter_mut().for_each(|c| c.number(next));
    }

    /// Puts `new` directly into this node. In a utility node it becomes a choice.
    fn insert(&mut self, at: usize, new: Item, free: usize) {
        let new = match (self.kind == "utility", new.kind == "choice") {
            (true, false) => Item::new("choice", free, vec![new]),
            (false, true) => {
                let empty = || Item::new("sequence", free, Vec::new());
                new.children.into_iter().next().unwrap_or_else(empty)
            }
            _ => new,
        };
        self.children.insert(at.min(self.children.len()), new);
    }

    fn has_room(&self) -> bool {
        match inside(&self.kind) {
            Inside::Nothing => false,
            Inside::Many => true,
            Inside::One(_) => self.children.is_empty(),
        }
    }

    /// Puts `new` into the node `at`, or after it if there is no room. Returns
    /// its ID.
    pub fn add(&mut self, at: usize, mut new: Item) -> usize {
        let mut free = self.free();
        new.number(&mut free);
        let id = new.id;
        let mut at = at;
        if let Some(node) = self.find(at)
            && node.has_room()
        {
            node.insert(usize::MAX, new, free);
            return id;
        }
        // The nearest list that it is in.
        while let Some((parent, place)) = self.parent(at) {
            if inside(&parent.kind) == Inside::Many {
                parent.insert(place + 1, new, free);
                return id;
            }
            at = parent.id;
        }
        let first = std::mem::replace(self, Item::new("sequence", free, Vec::new()));
        self.children = vec![first, new];
        id
    }

    /// Puts `new` around the node `at`.
    pub fn wrap(&mut self, at: usize, mut new: Item) -> Result<usize, String> {
        let mut free = self.free();
        new.number(&mut free);
        let id = new.id;
        let node = self.find(at).ok_or("no such node")?;
        // A choice stays one, with the new node in it.
        let node = match node.kind == "choice" && !node.children.is_empty() {
            true => &mut node.children[0],
            false => node,
        };
        if inside(&new.kind) == Inside::Nothing {
            return Err(format!("nothing can be in a {} node", new.kind));
        }
        let old = std::mem::replace(node, new);
        node.children.clear();
        node.insert(0, old, free);
        Ok(id)
    }

    /// Puts what is in the node `at` in its place.
    pub fn unwrap(&mut self, at: usize) -> Result<usize, String> {
        let free = self.free();
        let node = self.find(at).ok_or("no such node")?;
        if node.kind == "choice" {
            return Err("a choice belongs to its utility node: move or remove it".into());
        }
        let mut children = std::mem::take(&mut node.children);
        let first = match children.first() {
            None => return Err("nothing is in it: remove it instead".into()),
            Some(first) => first.id,
        };
        if children.len() == 1 {
            let mut one = children.remove(0);
            if one.kind == "choice" && !one.children.is_empty() {
                one = one.children.remove(0);
            }
            let id = one.id;
            *node = one;
            return Ok(id);
        }
        let Some((parent, place)) = self
            .parent(at)
            .filter(|(p, _)| inside(&p.kind) == Inside::Many)
        else {
            return Err("there is room for only one node in its place".into());
        };
        parent.children.remove(place);
        for (i, child) in children.into_iter().enumerate() {
            parent.insert(place + i, child, free + i);
        }
        Ok(first)
    }

    /// Removes the node `at` and returns the one to select then.
    pub fn remove(&mut self, at: usize) -> usize {
        let Some((parent, place)) = self.parent(at) else {
            *self = Item::new("selector", 0, Vec::new());
            return 0;
        };
        parent.children.remove(place);
        let next = parent.children.get(place).or(parent.children.last());
        next.map_or(parent.id, |next| next.id)
    }

    /// Moves the node `at` into another one, before one that is in there.
    pub fn shift(
        &mut self,
        at: usize,
        into: usize,
        before: Option<usize>,
    ) -> Result<usize, String> {
        let free = self.free();
        let node = self.get(at).ok_or("no such node")?;
        if node.get(into).is_some() {
            return Err("a node can't go into itself".into());
        }
        let moved = node.clone();
        let mut next = self.clone();
        next.remove(at);
        let target = next.find(into).ok_or("no such node to go into")?;
        if !target.has_room() {
            return Err(format!("there is no room in a {} node", target.kind));
        }
        let place = before.and_then(|b| target.children.iter().position(|c| c.id == b));
        target.insert(place.unwrap_or(usize::MAX), moved, free);
        let id = if next.get(at).is_some() { at } else { into };
        *self = next;
        Ok(id)
    }
}

/// The name of an action or a fact: `"Patrol"` or `{"Chase": {"speed": 4}}`.
pub fn call_name(call: &Value) -> &str {
    let name = call.as_object().and_then(|c| c.keys().next());
    name.map_or(call.as_str().unwrap_or("?"), |name| name)
}

pub fn call_fields(call: &Value) -> Option<&Map<String, Value>> {
    call.as_object()?.values().next()?.as_object()
}

/// Sets the field at `path`, such as `if`, `0`, `below`. Null leaves it out.
pub fn set_at(fields: &mut Map<String, Value>, path: &[&str], value: Value) -> Result<(), String> {
    let [first, rest @ ..] = path else {
        return Err("'field' is empty".into());
    };
    if rest.is_empty() {
        match value {
            Value::Null => drop(fields.remove(*first)),
            value => drop(fields.insert((*first).to_owned(), value)),
        }
        return Ok(());
    }
    let none = || format!("there is no field '{first}'");
    if matches!(*first, "action" | "fact") {
        // Its fields are one deeper, under its name.
        let call = fields.get_mut(*first).ok_or_else(none)?;
        if let Some(name) = call.as_str() {
            *call = json!({ name: {} });
        }
        let inner = call.as_object_mut().and_then(|c| c.values_mut().next());
        let inner = inner.and_then(Value::as_object_mut).ok_or_else(none)?;
        return set_at(inner, rest, value);
    }
    let mut slot = fields.get_mut(*first).ok_or_else(none)?;
    let mut rest = rest;
    if let (Some(list), [index, more @ ..]) = (slot.as_array().map(Vec::len), rest) {
        let index = index.parse::<usize>().ok().filter(|i| *i < list);
        let index = index.ok_or_else(|| format!("'{first}' has {list} entries"))?;
        slot = &mut slot[index];
        rest = more;
    }
    if rest.is_empty() {
        *slot = value;
        return Ok(());
    }
    set_at(slot.as_object_mut().ok_or_else(none)?, rest, value)
}

/// How long a line gets before what is in it goes onto its own lines.
const LINE: usize = 100;

/// The names that come first in the text of a node, and those that come last.
const FIRST: [&str; 3] = ["kind", "action", "fact"];
const LAST: [&str; 2] = ["of", "then"];

/// The text of a tree's file: as much on a line as fits.
pub fn tree_text(tree: &Value) -> String {
    let mut out = String::new();
    write(tree, 0, &mut out);
    out
}

fn sorted(map: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut all: Vec<_> = map.iter().collect();
    all.sort_by_key(|(name, _)| {
        let name = name.as_str();
        match LAST.contains(&name) {
            true => FIRST.len() + 1,
            false => (FIRST.iter().position(|f| *f == name)).unwrap_or(FIRST.len()),
        }
    });
    all
}

/// `value` on one line.
fn line(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let all = sorted(map).into_iter();
            let all: Vec<_> = all
                .map(|(name, v)| format!("{}: {}", json!(name), line(v)))
                .collect();
            format!("{{{}}}", all.join(", "))
        }
        Value::Array(all) => {
            let all: Vec<_> = all.iter().map(line).collect();
            format!("[{}]", all.join(", "))
        }
        other => other.to_string(),
    }
}

fn write(value: &Value, indent: usize, out: &mut String) {
    let short = line(value);
    let begun = out.len() - out.rfind('\n').map_or(0, |n| n + 1);
    // Nodes in a list are easier to read each on a line.
    let nodes = |v: &Value| v["of"].as_array().is_some_and(|of| of.len() > 1);
    if begun + short.len() <= LINE && !nodes(value) {
        out.push_str(&short);
        return;
    }
    let new_line = |out: &mut String, indent: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', indent));
    };
    match value {
        Value::Object(map) => {
            out.push('{');
            for (i, (name, v)) in sorted(map).into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                    let long = line(v).len() > LINE / 2 || nodes(v);
                    if long && !v.is_array() {
                        new_line(out, indent + 1);
                    } else {
                        out.push(' ');
                    }
                }
                out.push_str(&format!("{}: ", json!(name)));
                write(v, indent + 1, out);
            }
            out.push('}');
        }
        Value::Array(all) => {
            out.push('[');
            for (i, v) in all.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                new_line(out, indent + 2);
                write(v, indent + 2, out);
            }
            new_line(out, indent);
            out.push(']');
        }
        _ => out.push_str(&short),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Item {
        Item::read(&json!({"kind": "selector", "of": [
            {"kind": "when", "if": [{"fact": "Near", "below": 3}], "then": {"kind": "do", "action": "Wave"}},
            {"kind": "utility", "of": [
                {"then": {"kind": "do", "action": "Rest"}, "weight": 0.5},
                {"then": {"kind": "wait", "seconds": 2}}
            ]}
        ]}))
    }

    fn kinds(item: &Item) -> String {
        let mut out = Vec::new();
        item.each(0, &mut |i, depth| out.push(format!("{depth}{}", i.kind)));
        out.join(" ")
    }

    #[test]
    fn trees_are_read_and_written() {
        let item = tree();
        assert_eq!(
            kinds(&item),
            "0selector 1when 2do 1utility 2choice 3do 2choice 3wait"
        );
        assert_eq!(Item::read(&item.write()), item);
        let text = tree_text(&item.write());
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), item.write());
        assert_eq!(text.lines().count(), 7, "{text}");
        assert!(
            text.starts_with("{\"kind\": \"selector\", \"of\": [\n"),
            "{text}"
        );
    }

    #[test]
    fn nodes_are_added_where_there_is_room() {
        let wait = || Item::read(&json!({"kind": "wait", "seconds": 1}));
        let mut item = tree();
        let new = item.add(3, wait());
        assert_eq!(item.place(new), Some(9), "a choice of its own");
        let mut item = tree();
        item.add(2, wait());
        assert_eq!(kinds(&item)[..29], *"0selector 1when 2do 1wait 1ut");
        let mut alone = wait();
        assert_eq!(alone.add(0, wait()), 1);
        assert_eq!(kinds(&alone), "0sequence 1wait 1wait");
    }

    #[test]
    fn nodes_go_around_others_and_away() {
        let mut item = tree();
        let new = Item::read(&json!({"kind": "cooldown", "seconds": 5}));
        let id = item.wrap(4, new).unwrap();
        assert_eq!(item.place(id), Some(5));
        assert!(kinds(&item).contains("2choice 3cooldown 4do"));
        item.unwrap(id).unwrap();
        assert_eq!(item, tree());
        assert!(item.unwrap(2).is_err() && item.unwrap(4).is_err());
        // Two choices take the place of their utility node.
        item.unwrap(3).unwrap();
        assert_eq!(kinds(&item), "0selector 1when 2do 1do 1wait");
        assert_eq!(item.remove(0), 0);
        assert_eq!(item.write(), json!({"kind": "selector", "of": []}));
    }

    #[test]
    fn what_needs_something_gets_an_empty_one() {
        let mut item = Item::read(&json!({"kind": "not", "of": {"kind": "do", "action": "A"}}));
        assert_eq!(item.remove(1), 0);
        assert_eq!(item.write()["of"], json!({"kind": "sequence", "of": []}));
        let mut when =
            Item::read(&json!({"kind": "when", "if": [], "then": {"kind": "do", "action": "A"}}));
        when.remove(1);
        assert_eq!(when.write(), json!({"kind": "when", "if": []}));
    }

    #[test]
    fn nodes_move_and_become_choices() {
        let mut item = tree();
        item.shift(1, 3, Some(6)).unwrap();
        assert_eq!(
            kinds(&item),
            "0selector 1utility 2choice 3do 2choice 3when 4do 2choice 3wait"
        );
        let mut item = tree();
        let id = item.shift(6, 0, Some(1)).unwrap();
        assert_eq!(kinds(&item)[..18], *"0selector 1wait 1w");
        assert_eq!(item.place(id), Some(0));
        assert!(tree().shift(3, 4, None).is_err());
        assert!(tree().shift(1, 2, None).is_err());
    }

    #[test]
    fn fields_are_set_deep_inside() {
        let mut fields = tree().get(1).unwrap().fields.clone();
        set_at(&mut fields, &["if", "0", "below"], Value::Null).unwrap();
        set_at(&mut fields, &["if", "0", "fact", "of"], json!("cat")).unwrap();
        set_at(&mut fields, &["keep"], json!(false)).unwrap();
        assert_eq!(
            Value::Object(fields.clone()),
            json!({"if": [{"fact": {"Near": {"of": "cat"}}}], "keep": false})
        );
        assert!(set_at(&mut fields, &["if", "3", "not"], json!(true)).is_err());
        assert!(set_at(&mut fields, &["pick", "among"], json!(1)).is_err());
    }
}
