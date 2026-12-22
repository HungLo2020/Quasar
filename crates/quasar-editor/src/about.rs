//! What Quasar's own components are for, in a few words: for the list of
//! components to add and the inspector. A component that isn't here is the
//! game's own.

/// Names and descriptions, sorted by name.
pub const COMPONENTS: &[(&str, &str)] = &[
    (
        "Agent",
        "walks to a target by itself, around what is in the way",
    ),
    ("AgentTarget", "where an agent walks to"),
    ("Animation", "plays a clip of the model or sprite sheet"),
    ("BlocksLight", "throws shadows in 2D light"),
    ("Body", "moves and falls by physics"),
    (
        "BouncedLight",
        "light from walls and floors onto what is beside them",
    ),
    ("Camera", "a view into the world"),
    (
        "Character",
        "walks, climbs steps and jumps when your code says so",
    ),
    ("ChaseCamera", "keeps a camera behind something that moves"),
    ("Collider", "is solid, or notices what touches it"),
    ("Connects", "which machines a new machine is connected to"),
    ("DayTime", "the time of day, which goes on by itself"),
    ("Dice", "its own source of chance"),
    ("EachPlayer", "every player gets one of these"),
    ("Factory", "runs the machines of its level"),
    ("Floats", "swims or sinks in water"),
    ("Foliage", "grass, trees and stones on terrain"),
    ("FollowCamera", "a 2D camera comes after what it is in"),
    ("Force", "pushes a body all the time"),
    ("GameUuid", "an identity that no other object has"),
    ("InFactory", "which machine of the factory it is"),
    ("Inventory", "slots with items in them"),
    ("Joint", "ties a body to what is above it"),
    ("Keep", "stays when another scene opens"),
    ("KeepsAwake", "keeps its level going when nobody is there"),
    ("Kind", "what this is, from the game's content files"),
    ("Level", "a place of its own, with what is below it"),
    ("Light", "a sun, a lamp or a spotlight"),
    ("Light2d", "a lamp in a 2D scene"),
    ("Lighting2d", "makes a 2D scene dark where no light falls"),
    ("Lighting3d", "reflections and light from the sky"),
    ("Look", "fog, bloom and colours of the picture"),
    ("LoosePlant", "one plant by itself, such as a falling tree"),
    ("Machine", "makes, moves or stores things in a factory"),
    (
        "Material",
        "what a mesh is made of: metal, roughness, bumps",
    ),
    ("Mesh", "draws a shape or a model"),
    ("MovingOrigin", "keeps far away places exact"),
    ("Name", "what code and people call it"),
    ("NetworkId", "how the players' computers know it"),
    ("OnlyIn", "is there only in one state of the game"),
    ("Owner", "the player who steers it"),
    ("Particles", "lets out sparks, smoke or rain"),
    ("Persistent", "is saved with the world"),
    ("Piece", "a part of something the player builds"),
    ("ReflectionProbe", "mirrors a room in what is in it"),
    (
        "Replicated",
        "is sent to other players, by rules of its own",
    ),
    ("Seat", "a place to sit"),
    ("SeenByOthers", "is hidden from the player it belongs to"),
    ("ShaderPack", "draws the scene through a shader pack"),
    ("Shared", "is the same for everyone in the game"),
    ("Sky", "the sky, and the light of its sun and moon"),
    ("Sound", "plays a sound from where it is"),
    ("SoundListener", "whose ears the game is heard with"),
    ("Sprite", "draws a flat picture"),
    ("SynchedData", "values that other players see"),
    ("Terrain", "hills and plains"),
    ("Text", "words in the world"),
    ("TileMap", "draws a map of tiles"),
    ("TileViewer", "keeps the tiles around it loaded"),
    ("TileWorld", "a world of tiles without an end"),
    ("Transform", "where it is, how it is turned and how big"),
    ("Turn", "its place in the order of turns"),
    ("UiBar", "shows how much there is, such as health"),
    ("UiButton", "something to click"),
    ("UiChoice", "a list to choose from"),
    ("UiEffect", "turns, masks or blends a part of the screen"),
    ("UiLabel", "words on the screen"),
    ("UiPanel", "a box on the screen for what is below it"),
    ("UiPicture", "a picture on the screen"),
    ("UiPlace", "where a part of the screen is, and how large"),
    ("UiSlider", "a handle to drag"),
    ("UiSlot", "a box with a picture and a number"),
    ("UiSlots", "the slots of an inventory"),
    ("UiTextBox", "a line to type in"),
    ("UiTip", "shows more while the mouse is on it"),
    ("UiToggle", "a switch"),
    ("Vehicle", "drives on wheels"),
    ("Velocity", "how fast a body goes"),
    ("VoxelOutline", "lines around some blocks"),
    ("VoxelViewer", "keeps the blocks around it loaded"),
    ("VoxelWorld", "a world made of blocks"),
    ("Water", "a sea, a lake or a river"),
    ("Weather", "rain, snow, storm or clear sky"),
    ("Wheel", "a wheel of a vehicle"),
    ("WorldPosition", "where it is in its level, exactly"),
    ("WorldValues", "named numbers of a world or an area"),
];

/// What `component` is for, if it is one of Quasar's.
pub fn about(component: &str) -> Option<&'static str> {
    let at = COMPONENTS.binary_search_by_key(&component, |(name, _)| *name);
    at.ok().map(|i| COMPONENTS[i].1)
}

#[cfg(test)]
mod tests {
    #[test]
    fn components_are_sorted_to_be_found() {
        assert!(super::COMPONENTS.is_sorted_by(|a, b| a.0 < b.0));
        assert_eq!(super::about("Camera"), Some("a view into the world"));
        assert_eq!(super::about("Hero"), None);
    }
}
