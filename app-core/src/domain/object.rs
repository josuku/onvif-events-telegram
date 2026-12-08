use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct Object {
    pub class: ObjectClass,
    pub confidence: f32,
    pub bbox: BoundingBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct BoundingBox {
    pub x1: f32, // X upper left (px)
    pub y1: f32, // Y upper left (px)
    pub x2: f32, // X lower right (px)
    pub y2: f32, // Y lower right (px)
}

#[derive(Deserialize, Serialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "kebab-case")]
pub enum ObjectClass {
    Person,
    Bicycle,
    Car,
    Motorcycle,
    Airplane,
    Bus,
    Train,
    Truck,
    Boat,
    TrafficLight,
    FireHydrant,
    StopSign,
    ParkingMeter,
    Bench,
    Bird,
    Cat,
    Dog,
    Horse,
    Sheep,
    Cow,
    Elephant,
    Bear,
    Zebra,
    Giraffe,
    Backpack,
    Umbrella,
    Handbag,
    Tie,
    Suitcase,
    Frisbee,
    Skis,
    Snowboard,
    SportsBall,
    Kite,
    BaseballBat,
    BaseballGlove,
    Skateboard,
    Surfboard,
    TennisRacket,
    Bottle,
    WineGlass,
    Cup,
    Fork,
    Knife,
    Spoon,
    Bowl,
    Banana,
    Apple,
    Sandwich,
    Orange,
    Broccoli,
    Carrot,
    HotDog,
    Pizza,
    Donut,
    Cake,
    Chair,
    Couch,
    PottedPlant,
    Bed,
    DiningTable,
    Toilet,
    Tv,
    Laptop,
    Mouse,
    Remote,
    Keyboard,
    CellPhone,
    Microwave,
    Oven,
    Toaster,
    Sink,
    Refrigerator,
    Book,
    Clock,
    Vase,
    Scissors,
    TeddyBear,
    HairDrier,
    Toothbrush,
    Unknown,
}

impl std::str::FromStr for ObjectClass {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        let normalized = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
        match normalized.as_str() {
            "person" => Ok(Self::Person),
            "bicycle" => Ok(Self::Bicycle),
            "car" => Ok(Self::Car),
            "motorcycle" => Ok(Self::Motorcycle),
            "airplane" => Ok(Self::Airplane),
            "bus" => Ok(Self::Bus),
            "train" => Ok(Self::Train),
            "truck" => Ok(Self::Truck),
            "boat" => Ok(Self::Boat),
            "traffic-light" => Ok(Self::TrafficLight),
            "fire-hydrant" => Ok(Self::FireHydrant),
            "stop-sign" => Ok(Self::StopSign),
            "parking-meter" => Ok(Self::ParkingMeter),
            "bench" => Ok(Self::Bench),
            "bird" => Ok(Self::Bird),
            "cat" => Ok(Self::Cat),
            "dog" => Ok(Self::Dog),
            "horse" => Ok(Self::Horse),
            "sheep" => Ok(Self::Sheep),
            "cow" => Ok(Self::Cow),
            "elephant" => Ok(Self::Elephant),
            "bear" => Ok(Self::Bear),
            "zebra" => Ok(Self::Zebra),
            "giraffe" => Ok(Self::Giraffe),
            "backpack" => Ok(Self::Backpack),
            "umbrella" => Ok(Self::Umbrella),
            "handbag" => Ok(Self::Handbag),
            "tie" => Ok(Self::Tie),
            "suitcase" => Ok(Self::Suitcase),
            "frisbee" => Ok(Self::Frisbee),
            "skis" => Ok(Self::Skis),
            "snowboard" => Ok(Self::Snowboard),
            "sports-ball" => Ok(Self::SportsBall),
            "kite" => Ok(Self::Kite),
            "baseball-bat" => Ok(Self::BaseballBat),
            "baseball-glove" => Ok(Self::BaseballGlove),
            "skateboard" => Ok(Self::Skateboard),
            "surfboard" => Ok(Self::Surfboard),
            "tennis-racket" => Ok(Self::TennisRacket),
            "bottle" => Ok(Self::Bottle),
            "wine-glass" => Ok(Self::WineGlass),
            "cup" => Ok(Self::Cup),
            "fork" => Ok(Self::Fork),
            "knife" => Ok(Self::Knife),
            "spoon" => Ok(Self::Spoon),
            "bowl" => Ok(Self::Bowl),
            "banana" => Ok(Self::Banana),
            "apple" => Ok(Self::Apple),
            "sandwich" => Ok(Self::Sandwich),
            "orange" => Ok(Self::Orange),
            "broccoli" => Ok(Self::Broccoli),
            "carrot" => Ok(Self::Carrot),
            "hot-dog" => Ok(Self::HotDog),
            "pizza" => Ok(Self::Pizza),
            "donut" => Ok(Self::Donut),
            "cake" => Ok(Self::Cake),
            "chair" => Ok(Self::Chair),
            "couch" => Ok(Self::Couch),
            "potted-plant" => Ok(Self::PottedPlant),
            "bed" => Ok(Self::Bed),
            "dining-table" => Ok(Self::DiningTable),
            "toilet" => Ok(Self::Toilet),
            "tv" => Ok(Self::Tv),
            "laptop" => Ok(Self::Laptop),
            "mouse" => Ok(Self::Mouse),
            "remote" => Ok(Self::Remote),
            "keyboard" => Ok(Self::Keyboard),
            "cell-phone" => Ok(Self::CellPhone),
            "microwave" => Ok(Self::Microwave),
            "oven" => Ok(Self::Oven),
            "toaster" => Ok(Self::Toaster),
            "sink" => Ok(Self::Sink),
            "refrigerator" => Ok(Self::Refrigerator),
            "book" => Ok(Self::Book),
            "clock" => Ok(Self::Clock),
            "vase" => Ok(Self::Vase),
            "scissors" => Ok(Self::Scissors),
            "teddy-bear" => Ok(Self::TeddyBear),
            "hair-drier" => Ok(Self::HairDrier),
            "toothbrush" => Ok(Self::Toothbrush),
            "unknown" => Ok(Self::Unknown),
            other => Err(format!("unknown object class: {other}")),
        }
    }
}

impl From<&str> for ObjectClass {
    fn from(name: &str) -> Self {
        name.parse().unwrap_or(Self::Unknown)
    }
}

impl std::fmt::Display for ObjectClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = serde_json::to_string(self).map_err(|_| std::fmt::Error)?;
        write!(f, "{}", value.trim_matches('"'))
    }
}

impl std::fmt::Display for Object {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({:.0}%)", self.class, self.confidence * 100.0)
        // write!(
        //     f,
        //     "{} ({:.0}%) [{:.1}, {:.1}] -> [{:.1}, {:.1}]",
        //     self.class,
        //     self.confidence * 100.0,
        //     self.bbox.x1,
        //     self.bbox.y1,
        //     self.bbox.x2,
        //     self.bbox.y2,
        // )
    }
}

pub fn object_classes_to_string(types: &[ObjectClass]) -> String {
    types
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn string_to_object_classes(value: &str) -> Vec<ObjectClass> {
    value
        .trim()
        .split(',')
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .map(ObjectClass::from)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{ObjectClass, string_to_object_classes};

    #[test]
    fn test_object_class_from_str_parses_kebab_case_and_rejects_invalid() {
        assert_eq!("person".parse::<ObjectClass>(), Ok(ObjectClass::Person));
        assert_eq!(
            "potted-plant".parse::<ObjectClass>(),
            Ok(ObjectClass::PottedPlant)
        );
        assert_eq!(
            "POTTED PLANT".parse::<ObjectClass>(),
            Ok(ObjectClass::PottedPlant)
        );
        assert_eq!("unknown".parse::<ObjectClass>(), Ok(ObjectClass::Unknown));
        assert!("not-a-coco-class".parse::<ObjectClass>().is_err());
        assert_eq!(ObjectClass::from("potted-plant"), ObjectClass::PottedPlant);
    }

    #[test]
    fn test_string_to_object_classes_skips_empty_and_preserves_explicit_unknown() {
        assert!(string_to_object_classes("").is_empty());
        assert!(string_to_object_classes(" , ").is_empty());
        assert_eq!(
            string_to_object_classes("person, unknown"),
            vec![ObjectClass::Person, ObjectClass::Unknown]
        );
    }

    #[test]
    fn test_object_class_from_str_handles_yolo_space_separated_coco_names() {
        let cases = [
            ("traffic light", ObjectClass::TrafficLight),
            ("fire hydrant", ObjectClass::FireHydrant),
            ("stop sign", ObjectClass::StopSign),
            ("parking meter", ObjectClass::ParkingMeter),
            ("sports ball", ObjectClass::SportsBall),
            ("baseball bat", ObjectClass::BaseballBat),
            ("baseball glove", ObjectClass::BaseballGlove),
            ("tennis racket", ObjectClass::TennisRacket),
            ("wine glass", ObjectClass::WineGlass),
            ("hot dog", ObjectClass::HotDog),
            ("potted plant", ObjectClass::PottedPlant),
            ("dining table", ObjectClass::DiningTable),
            ("cell phone", ObjectClass::CellPhone),
            ("teddy bear", ObjectClass::TeddyBear),
            ("hair drier", ObjectClass::HairDrier),
        ];
        for (raw, expected) in cases {
            assert_eq!(raw.parse::<ObjectClass>(), Ok(expected), "failed for {raw}");
            assert_eq!(ObjectClass::from(raw), expected, "from failed for {raw}");
        }
    }
}
