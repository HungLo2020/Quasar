//! Opt-in type registration for the engine layer.
//!
//! Register a component or resource once and tools can see it without
//! knowing its Rust type: inspectors list it, scenes and saves serialize it,
//! remote control reads and writes single fields by path.
//!
//! Registered types are reflected through `serde`: a value is read as a
//! [`serde_json::Value`] and written back by deserializing the edited value.
//! Any type that derives `Serialize` and `Deserialize` qualifies, which is
//! how game types already persist, so no extra derive is needed and games
//! never see `bevy_reflect` (its derive cannot be re-exported behind the
//! facade, and the tools only need values, not dynamic method calls).
//!
//! Paths are `Type` or `Type.field.0.inner`: a registered name, then object
//! keys and array indices separated by dots.
//!
//! ```
//! use quasar_ecs::prelude::*;
//! use quasar_reflect::{TypeRegistry, reflect_get, reflect_set};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Component, Serialize, Deserialize, Default)]
//! struct Health { current: i32, max: i32 }
//!
//! let mut world = World::new();
//! world.init_resource::<TypeRegistry>();
//! world.resource_mut::<TypeRegistry>().register_component::<Health>();
//! let e = world.spawn(Health { current: 5, max: 10 }).id();
//! reflect_set(&mut world, e, "Health.current", 9.into()).unwrap();
//! assert_eq!(reflect_get(&world, e, "Health.current").unwrap(), 9);
//! ```

mod order;
#[cfg(feature = "tools")]
mod remote;

use quasar_ecs::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::any::TypeId;
use std::collections::BTreeMap;
use std::fmt;

#[cfg(feature = "tools")]
pub use remote::ReflectRemotePlugin;

/// What a registered type is stored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A component on entities.
    Component,
    /// A world resource.
    Resource,
    /// A component that the engine keeps for others to read, such as how far an
    /// agent has come. It is not part of scenes and can't be written.
    State,
}

/// A reflection failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReflectError {
    /// No type is registered under this name.
    UnknownType(String),
    /// The entity does not exist or lacks the component (or the resource is
    /// absent).
    Missing(String),
    /// The path does not name a field of the value.
    BadPath(String),
    /// The value does not deserialize into the type.
    Invalid(String),
    /// The type is registered as the other kind.
    WrongKind(String),
}

impl fmt::Display for ReflectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownType(t) => write!(f, "unknown type '{t}'"),
            Self::Missing(m) => write!(f, "missing {m}"),
            Self::BadPath(p) => write!(f, "no field at '{p}'"),
            Self::Invalid(e) => write!(f, "invalid value: {e}"),
            Self::WrongKind(t) => write!(f, "'{t}' is registered as the other kind"),
        }
    }
}

impl std::error::Error for ReflectError {}

type Getter = fn(&World, Option<Entity>) -> Option<Result<Value, String>>;
type Setter = fn(&mut World, Option<Entity>, Value) -> Result<(), String>;
type Remover = fn(&mut World, Option<Entity>) -> bool;
type Defaulter = fn() -> Option<Value>;
type Checker = fn(&Value) -> Result<(), String>;
type Normalizer = fn(&Value) -> Result<Value, String>;
type Orderer = fn(&Value) -> Result<Vec<String>, String>;
type Preparer = fn(Value) -> Result<Insert, String>;
type Insert = Box<dyn FnOnce(&mut EntityWorldMut) + Send + Sync>;

/// A component read from its value and ready to go on an entity: see
/// [`TypeRegistry::prepare`].
pub struct Prepared(Insert);

impl Prepared {
    /// Puts the component on `entity`.
    pub fn insert(self, entity: &mut EntityWorldMut) {
        (self.0)(entity);
    }
}

impl fmt::Debug for Prepared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Prepared")
    }
}

/// One registered type.
#[derive(Clone)]
pub struct Registration {
    name: String,
    type_name: &'static str,
    type_id: TypeId,
    kind: Kind,
    get: Getter,
    set: Setter,
    remove: Remover,
    default: Defaulter,
    check: Checker,
    normalize: Normalizer,
    order: Orderer,
    prepare: Preparer,
}

impl Registration {
    /// The registered (short) name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The full Rust type name.
    pub fn type_name(&self) -> &'static str {
        self.type_name
    }

    /// The type, for looking it up in a world.
    pub fn type_id(&self) -> TypeId {
        self.type_id
    }

    /// Component or resource.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The type's `Default` value, if it has one registered.
    pub fn default_value(&self) -> Option<Value> {
        (self.default)()
    }

    /// Whether `value` deserializes as the type (editors validate edits
    /// with it before they touch a world).
    pub fn check(&self, value: &Value) -> Result<(), String> {
        (self.check)(value)
    }

    /// `value` read as the type and written back: every field the type
    /// has, defaults included, and none it does not.
    pub fn normalize(&self, value: &Value) -> Result<Value, String> {
        (self.normalize)(value)
    }

    /// The paths of the fields of `value` that the type doesn't have and so
    /// ignores, such as a misspelled one. Empty when `value` isn't one of
    /// the type at all, which [`Registration::check`] reports.
    pub fn unknown_fields(&self, value: &Value) -> Vec<String> {
        let Ok(known) = self.normalize(value) else {
            return Vec::new();
        };
        let mut found = Vec::new();
        only_in(value, &known, "", &mut found);
        // A type may read a field that it doesn't write (another name for a
        // field, a default left out). It is unknown only if anything can be
        // in it and makes no difference.
        found.retain(|path| {
            let parts: Vec<&str> = path.split('.').collect();
            [Value::from("?"), Value::Array(vec![Value::Null; 7])]
                .into_iter()
                .all(|anything| {
                    let mut value = value.clone();
                    let Ok(field) = field_mut(&mut value, &parts, path) else {
                        return false;
                    };
                    *field = anything;
                    self.normalize(&value).as_ref() == Ok(&known)
                })
        });
        found
    }

    /// The paths of the fields of `value` (`shape`, `shape.size`), as the
    /// Rust type declares them. A [`Value`] has them in order of the
    /// alphabet.
    pub fn field_order(&self, value: &Value) -> Result<Vec<String>, String> {
        (self.order)(value)
    }
}

impl fmt::Debug for Registration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Registration")
            .field("name", &self.name)
            .field("type_name", &self.type_name)
            .field("kind", &self.kind)
            .finish()
    }
}

/// The registered types (a resource), by name in sorted order.
#[derive(Resource, Default, Debug, Clone)]
pub struct TypeRegistry {
    types: BTreeMap<String, Registration>,
}

/// The last path segment of a type name, generics kept: `a::b::Foo<c::Bar>`
/// becomes `Foo<Bar>`.
pub fn short_name(type_name: &str) -> String {
    let mut out = String::new();
    let mut segment = String::new();
    for c in type_name.chars() {
        match c {
            ':' => segment.clear(),
            '<' | '>' | ',' | ' ' | '(' | ')' | '[' | ']' | ';' | '&' => {
                out.push_str(&segment);
                segment.clear();
                out.push(c);
            }
            _ => segment.push(c),
        }
    }
    out.push_str(&segment);
    out
}

/// Reads a `T`. A type without fields is `null` to serde; `{}` is one too.
fn from_value<T: DeserializeOwned>(value: &Value) -> Result<T, String> {
    let read = T::deserialize(value);
    match value {
        Value::Object(fields) if fields.is_empty() => {
            read.or_else(|e| T::deserialize(&Value::Null).map_err(|_| e))
        }
        _ => read,
    }
    .map_err(|e| e.to_string())
}

fn round_trip<T: Serialize + DeserializeOwned>(value: &Value) -> Result<Value, String> {
    let t: T = from_value(value)?;
    serde_json::to_value(t).map_err(|e| e.to_string())
}

/// The paths of what is in the objects of `value` and not in `known`.
fn only_in(value: &Value, known: &Value, path: &str, found: &mut Vec<String>) {
    let inner = |part: &str| match path {
        "" => part.to_owned(),
        _ => format!("{path}.{part}"),
    };
    match (value, known) {
        (Value::Object(value), Value::Object(known)) => {
            for (name, value) in value {
                match known.get(name) {
                    Some(known) => only_in(value, known, &inner(name), found),
                    None => found.push(inner(name)),
                }
            }
        }
        (Value::Array(value), Value::Array(known)) => {
            for (i, (value, known)) in value.iter().zip(known).enumerate() {
                only_in(value, known, &inner(&i.to_string()), found);
            }
        }
        _ => {}
    }
}

fn fields_in_order<T: Serialize + DeserializeOwned>(value: &Value) -> Result<Vec<String>, String> {
    let t: T = from_value(value)?;
    let text = serde_json::to_string(&t).map_err(|e| e.to_string())?;
    order::paths(&text)
}

fn no_default() -> Option<Value> {
    None
}

impl TypeRegistry {
    /// Registers component `C` under its short type name.
    ///
    /// # Panics
    ///
    /// When another type has that name: see
    /// [`register_component_as`](Self::register_component_as).
    pub fn register_component<C>(&mut self) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned,
    {
        self.register_component_as::<C>(&short_name(std::any::type_name::<C>()))
    }

    /// Registers component `C` under `name`.
    pub fn register_component_as<C>(&mut self, name: &str) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned,
    {
        self.insert(Registration {
            name: name.to_owned(),
            type_name: std::any::type_name::<C>(),
            type_id: TypeId::of::<C>(),
            kind: Kind::Component,
            get: |world, entity| {
                let c = world.get::<C>(entity?)?;
                Some(serde_json::to_value(c).map_err(|e| e.to_string()))
            },
            set: |world, entity, value| {
                let entity = entity.ok_or("no entity")?;
                let c: C = from_value(&value)?;
                let mut e = world
                    .get_entity_mut(entity)
                    .map_err(|_| "no such entity".to_owned())?;
                e.insert(c);
                Ok(())
            },
            remove: |world, entity| {
                entity
                    .and_then(|e| world.get_entity_mut(e).ok())
                    .and_then(|mut e| e.take::<C>())
                    .is_some()
            },
            default: no_default,
            check: |value| from_value::<C>(value).map(drop),
            normalize: round_trip::<C>,
            order: fields_in_order::<C>,
            prepare: |value| {
                let c: C = from_value(&value)?;
                Ok(Box::new(move |e| {
                    e.insert(c);
                }))
            },
        })
    }

    /// Registers component `C` as a [`Kind::State`], under its short type name
    /// unless something else has it.
    pub fn register_state<C: Component + Serialize>(&mut self) -> &mut Self {
        let name = short_name(std::any::type_name::<C>());
        if self.types.contains_key(&name) {
            return self;
        }
        const READ_ONLY: &str = "it can only be read";
        self.insert(Registration {
            name,
            type_name: std::any::type_name::<C>(),
            type_id: TypeId::of::<C>(),
            kind: Kind::State,
            get: |world, entity| {
                let c = world.get::<C>(entity?)?;
                Some(serde_json::to_value(c).map_err(|e| e.to_string()))
            },
            set: |_, _, _| Err(READ_ONLY.to_owned()),
            remove: |_, _| false,
            default: no_default,
            check: |_| Err(READ_ONLY.to_owned()),
            normalize: |_| Err(READ_ONLY.to_owned()),
            order: |_| Err(READ_ONLY.to_owned()),
            prepare: |_| Err(READ_ONLY.to_owned()),
        })
    }

    /// Registers resource `R` under its short type name.
    pub fn register_resource<R>(&mut self) -> &mut Self
    where
        R: Resource + Serialize + DeserializeOwned,
    {
        self.register_resource_as::<R>(&short_name(std::any::type_name::<R>()))
    }

    /// Registers resource `R` under `name`.
    pub fn register_resource_as<R>(&mut self, name: &str) -> &mut Self
    where
        R: Resource + Serialize + DeserializeOwned,
    {
        self.insert(Registration {
            name: name.to_owned(),
            type_name: std::any::type_name::<R>(),
            type_id: TypeId::of::<R>(),
            kind: Kind::Resource,
            get: |world, _| {
                let r = world.get_resource::<R>()?;
                Some(serde_json::to_value(r).map_err(|e| e.to_string()))
            },
            set: |world, _, value| {
                let r: R = from_value(&value)?;
                world.insert_resource(r);
                Ok(())
            },
            remove: |world, _| world.remove_resource::<R>().is_some(),
            default: no_default,
            check: |value| from_value::<R>(value).map(drop),
            normalize: round_trip::<R>,
            order: fields_in_order::<R>,
            prepare: |_| Err("it is a resource".to_owned()),
        })
    }

    /// Records `T::default()` as the default value of the type registered
    /// for `T` (for inspectors' "add component" and scene defaults).
    pub fn with_default<T: Default + Serialize + 'static>(&mut self) -> &mut Self {
        let type_name = std::any::type_name::<T>();
        if let Some(r) = self.types.values_mut().find(|r| r.type_name == type_name) {
            r.default = || serde_json::to_value(T::default()).ok();
        }
        self
    }

    fn insert(&mut self, mut registration: Registration) -> &mut Self {
        // Several plugins may register the same type; its default stays.
        let known = self.types.get(&registration.name);
        // A game's own type may have the name of a state.
        if let Some(known) = known.filter(|known| known.kind != Kind::State) {
            assert!(
                known.type_id == registration.type_id,
                "both {} and {} are called \"{}\": register one of them under \
                 another name, with TypeRegistry::register_component_as",
                known.type_name,
                registration.type_name,
                registration.name,
            );
            registration.default = known.default;
        }
        self.types.insert(registration.name.clone(), registration);
        self
    }

    /// The registration named `name`.
    pub fn get(&self, name: &str) -> Option<&Registration> {
        self.types.get(name)
    }

    /// Reads a component from its value without a world, so on any thread.
    /// What is left to do is [`Prepared::insert`].
    pub fn prepare(&self, name: &str, value: Value) -> Result<Prepared, ReflectError> {
        let known = self.types.get(name);
        let registration = known.ok_or_else(|| ReflectError::UnknownType(name.to_owned()))?;
        if registration.kind != Kind::Component {
            return Err(ReflectError::WrongKind(name.to_owned()));
        }
        let insert = (registration.prepare)(value).map_err(ReflectError::Invalid)?;
        Ok(Prepared(insert))
    }

    /// The registration for Rust type `T`.
    pub fn get_type<T: 'static>(&self) -> Option<&Registration> {
        let type_name = std::any::type_name::<T>();
        self.types.values().find(|r| r.type_name == type_name)
    }

    /// All registrations, sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = &Registration> {
        self.types.values()
    }

    /// The number of registered types.
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// Whether nothing is registered.
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }
}

/// Splits `Type.a.b` into the registration name and the field path. Type
/// names may contain dots inside generic arguments only if registered with a
/// custom name, so the first segment is the name.
fn split_path(path: &str) -> (&str, Vec<&str>) {
    let mut parts = path.split('.');
    let name = parts.next().unwrap_or("");
    (name, parts.filter(|p| !p.is_empty()).collect())
}

fn field<'v>(mut value: &'v Value, fields: &[&str], path: &str) -> Result<&'v Value, ReflectError> {
    for f in fields {
        value = match value {
            Value::Object(map) => map.get(*f),
            Value::Array(items) => f.parse::<usize>().ok().and_then(|i| items.get(i)),
            _ => None,
        }
        .ok_or_else(|| ReflectError::BadPath(path.to_owned()))?;
    }
    Ok(value)
}

fn field_mut<'v>(
    mut value: &'v mut Value,
    fields: &[&str],
    path: &str,
) -> Result<&'v mut Value, ReflectError> {
    for f in fields {
        value = match value {
            Value::Object(map) => map.get_mut(*f),
            Value::Array(items) => f.parse::<usize>().ok().and_then(|i| items.get_mut(i)),
            _ => None,
        }
        .ok_or_else(|| ReflectError::BadPath(path.to_owned()))?;
    }
    Ok(value)
}

fn registration(world: &World, name: &str) -> Result<Registration, ReflectError> {
    world
        .get_resource::<TypeRegistry>()
        .and_then(|r| r.get(name))
        .cloned()
        .ok_or_else(|| ReflectError::UnknownType(name.to_owned()))
}

fn read(world: &World, entity: Option<Entity>, path: &str) -> Result<Value, ReflectError> {
    let (name, fields) = split_path(path);
    let reg = registration(world, name)?;
    match (reg.kind, entity) {
        (Kind::Component | Kind::State, None) | (Kind::Resource, Some(_)) => {
            return Err(ReflectError::WrongKind(name.to_owned()));
        }
        _ => {}
    }
    let value = (reg.get)(world, entity)
        .ok_or_else(|| ReflectError::Missing(name.to_owned()))?
        .map_err(ReflectError::Invalid)?;
    field(&value, &fields, path).cloned()
}

fn write(
    world: &mut World,
    entity: Option<Entity>,
    path: &str,
    new: Value,
) -> Result<(), ReflectError> {
    let (name, fields) = split_path(path);
    let reg = registration(world, name)?;
    match (reg.kind, entity) {
        (Kind::Component | Kind::State, None) | (Kind::Resource, Some(_)) => {
            return Err(ReflectError::WrongKind(name.to_owned()));
        }
        _ => {}
    }
    let value = if fields.is_empty() {
        new
    } else {
        let mut value = (reg.get)(world, entity)
            .ok_or_else(|| ReflectError::Missing(name.to_owned()))?
            .map_err(ReflectError::Invalid)?;
        *field_mut(&mut value, &fields, path)? = new;
        value
    };
    (reg.set)(world, entity, value).map_err(ReflectError::Invalid)
}

/// Reads a registered component (or one of its fields) of `entity`.
pub fn reflect_get(world: &World, entity: Entity, path: &str) -> Result<Value, ReflectError> {
    read(world, Some(entity), path)
}

/// Writes a registered component (or one of its fields) of `entity`. Writing
/// the whole component inserts it if the entity lacks it.
pub fn reflect_set(
    world: &mut World,
    entity: Entity,
    path: &str,
    value: Value,
) -> Result<(), ReflectError> {
    write(world, Some(entity), path, value)
}

/// Changes a registered component of `entity` in one go: `change` gets its
/// value, which is written back unless it gives an error.
pub fn reflect_change(
    world: &mut World,
    entity: Entity,
    name: &str,
    change: impl FnOnce(&mut Value) -> Result<(), String>,
) -> Result<(), ReflectError> {
    let reg = registration(world, name)?;
    if reg.kind != Kind::Component {
        return Err(ReflectError::WrongKind(name.to_owned()));
    }
    let mut value = (reg.get)(world, Some(entity))
        .ok_or_else(|| ReflectError::Missing(name.to_owned()))?
        .map_err(ReflectError::Invalid)?;
    change(&mut value).map_err(ReflectError::Invalid)?;
    (reg.set)(world, Some(entity), value).map_err(ReflectError::Invalid)
}

/// Removes a registered component from `entity`; `false` if it had none.
pub fn reflect_remove(world: &mut World, entity: Entity, name: &str) -> Result<bool, ReflectError> {
    let reg = registration(world, name)?;
    if reg.kind != Kind::Component {
        return Err(ReflectError::WrongKind(name.to_owned()));
    }
    Ok((reg.remove)(world, Some(entity)))
}

/// Reads a registered resource (or one of its fields).
pub fn reflect_resource(world: &World, path: &str) -> Result<Value, ReflectError> {
    read(world, None, path)
}

/// Writes a registered resource (or one of its fields).
pub fn reflect_set_resource(
    world: &mut World,
    path: &str,
    value: Value,
) -> Result<(), ReflectError> {
    write(world, None, path, value)
}

/// Every registered component of `entity`, by name (sorted), as JSON.
/// [`Kind::State`]s are left out.
pub fn reflect_entity(world: &World, entity: Entity) -> BTreeMap<String, Value> {
    reflect_kind(world, entity, Kind::Component)
}

/// Every registered [`Kind::State`] of `entity`, by name (sorted), as JSON.
pub fn reflect_states(world: &World, entity: Entity) -> BTreeMap<String, Value> {
    reflect_kind(world, entity, Kind::State)
}

fn reflect_kind(world: &World, entity: Entity, kind: Kind) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let Some(registry) = world.get_resource::<TypeRegistry>() else {
        return out;
    };
    for reg in registry.iter().filter(|r| r.kind == kind) {
        if let Some(Ok(value)) = (reg.get)(world, Some(entity)) {
            out.insert(reg.name.clone(), value);
        }
    }
    out
}

/// Registers the engine's own components: [`NetworkId`] and [`GameUuid`].
pub fn register_engine_types(registry: &mut TypeRegistry) {
    registry
        .register_component::<NetworkId>()
        .register_component::<GameUuid>()
        .register_component::<Name>();
}

/// Registration on a runtime app.
#[cfg(feature = "tools")]
pub trait ReflectExt {
    /// Registers component `C` (and the registry if needed).
    fn register_component<C>(&mut self) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned;
    /// Registers resource `R` (and the registry if needed).
    fn register_resource<R>(&mut self) -> &mut Self
    where
        R: Resource + Serialize + DeserializeOwned;
}

#[cfg(feature = "tools")]
impl ReflectExt for quasar_runtime::App {
    fn register_component<C>(&mut self) -> &mut Self
    where
        C: Component + Serialize + DeserializeOwned,
    {
        self.init_resource::<TypeRegistry>();
        self.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<C>();
        self
    }

    fn register_resource<R>(&mut self) -> &mut Self
    where
        R: Resource + Serialize + DeserializeOwned,
    {
        self.init_resource::<TypeRegistry>();
        self.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_resource::<R>();
        self
    }
}
