use crate::{
    database::abstraction::{KeyValueDatabaseEngine, KvExport},
    Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};

pub trait KeyValueJsonExporter {
    fn export_json_stream(&self, output: &mut dyn Write) -> Result<()>;
    fn import_json_stream(&self, input: &mut dyn Read) -> Result<()>;
}

#[derive(Serialize, Deserialize)]
struct Entry {
    tree: String,
    key: String,
    value: String,
}

struct JsonExporter<'a> {
    current_name: String,
    write: &'a mut dyn Write,
}
impl<'a> KvExport for JsonExporter<'a> {
    fn start_tree(&mut self, name: &str) -> Result<()> {
        self.current_name = name.to_owned();
        Ok(())
    }

    fn key_value(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        let entry = Entry {
            tree: self.current_name.clone(),
            key: STANDARD.encode(key),
            value: STANDARD.encode(value),
        };
        writeln!(self.write, "{}", serde_json::to_string(&entry).unwrap())?;
        Ok(())
    }

    fn end_tree(&mut self, _name: &str) -> Result<()> {
        Ok(())
    }
}

impl<T: KeyValueDatabaseEngine> KeyValueJsonExporter for T {
    fn export_json_stream(&self, output: &mut dyn Write) -> Result<()> {
        self.export(&mut JsonExporter {
            current_name: Default::default(),
            write: output,
        })?;
        Ok(())
    }
    fn import_json_stream(&self, input: &mut dyn Read) -> Result<()> {
        let bf = BufReader::new(input);
        //Just a cache to avoid to reopen the tree all the times
        let mut cur_tree = None;
        for line in bf.lines() {
            if let Ok(entry) = serde_json::from_str::<Entry>(&line?) {
                if let (Ok(key), Ok(value)) =
                    (STANDARD.decode(&entry.key), STANDARD.decode(&entry.value))
                {
                    let (tree, tree_name) = match cur_tree {
                        Some((tree, tree_name)) if tree_name == entry.tree => (tree, tree_name),
                        _ => {
                            let tree = self.open_tree(&entry.tree)?;
                            (tree, entry.tree.clone())
                        }
                    };
                    tree.insert(&key, &value)?;
                    cur_tree = Some((tree, tree_name));
                }
            }
        }
        Ok(())
    }
}
