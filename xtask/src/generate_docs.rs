use std::{
    fs::{File, create_dir_all},
    io::Write,
};

use conduit_config::rate_limiting::{
    ClientRestriction, Config, ConfigPreset, DocumentRestrictions, FederationRestriction,
};

const PRESETS: [ConfigPreset; 4] = [
    ConfigPreset::PrivateSmall,
    ConfigPreset::PrivateMedium,
    ConfigPreset::PublicMedium,
    ConfigPreset::PublicLarge,
];

pub fn run() {
    let mut markdown_text = String::new();

    macro_rules! push_restrictions {
        ($restriction_kind:ident) => {
            markdown_text.push_str(&format!("{}\n", $restriction_kind::container_doc_comment()));
            for (restriction, comment) in $restriction_kind::variant_doc_comments() {
                markdown_text.push_str(&format!(
                    "##### `{}`\n{}\n###### Defaults:\n| Preset | Global Timeframe | Global Burst Capacity | Target Timeframe | Target Burst Capacity |\n| --- | --- | --- | --- | --- |\n",
                    variant_to_string(&restriction),
                    comment
                ));

                for preset in PRESETS {
                    let preset_config = Config::get_preset(preset);
                    let global = preset_config.global.get(&restriction.into());
                    let target = preset_config.target.get(&restriction.into());
                    markdown_text.push_str(&format!(
                        "| `{}` | {} | {} requests | {} | {} requests |\n",
                        variant_to_string(&preset),
                        global.timeframe,
                        global.burst_capacity,
                        target.timeframe,
                        target.burst_capacity,
                    ))
                };
            }
        };
    }

    markdown_text.push_str("<!-- ANCHOR: client-restrictions -->\n");
    push_restrictions!(ClientRestriction);
    markdown_text.push_str("<!-- ANCHOR_END: client-restrictions -->\n");

    markdown_text.push_str("<!-- ANCHOR: federation-restrictions -->\n");
    push_restrictions!(FederationRestriction);
    markdown_text.push_str("<!-- ANCHOR_END: federation-restrictions -->\n");

    create_dir_all("./target/docs").unwrap();
    let mut file = File::create("./target/docs/rate-limiting.md").unwrap();

    file.write_all(markdown_text.as_bytes()).unwrap();
}

fn variant_to_string<T: serde::Serialize>(restriction: &T) -> String {
    // Maybe there is a better way to convert it to snake_case without extra dependencies added
    // to Cargo.lock
    serde_json::to_string(restriction)
        .expect("Unit variants can always serialize")
        .strip_prefix("\"")
        .expect("serde_json always adds this prefix")
        .strip_suffix("\"")
        .expect("serde_json always adds this suffix")
        .to_owned()
}
