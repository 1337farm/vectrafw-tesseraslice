//! M486 Exclude-Object Registry & Mid-Print Toolpath Pruner (`exclude_object.rs`).
//!
//! Provides cancel-object functionality compatible with Marlin `M486`, RepRapFirmware,
//! and Klipper/Moonraker `exclude_object`:
//! - Object registry maintaining unique identifiers, names, bounding boxes, and cancellation states.
//! - Mid-print dynamic exclusion: packets tagged with or located inside an excluded object's
//!   bounding box are zeroed or skipped by `VectraHostExecutive`.
//! - Protocol command parser for Flashforge `~M486` ASCII commands and Moonraker G-code script endpoints.

extern crate alloc;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Metadata and bounding geometry for a single printable object.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackedObject {
    pub id: usize,
    pub name: String,
    pub bbox: Option<[f32; 4]>, // [min_x, min_y, max_x, max_y] in mm
    pub is_excluded: bool,
}

/// Registry of known objects on the print bed.
pub struct ExcludeObjects {
    pub objects: Vec<TrackedObject>,
    pub current_object_id: Option<usize>,
}

impl Default for ExcludeObjects {
    fn default() -> Self {
        Self::new()
    }
}

impl ExcludeObjects {
    pub fn new() -> Self {
        Self {
            objects: Vec::new(),
            current_object_id: None,
        }
    }

    /// Clears all tracked objects.
    pub fn reset(&mut self) {
        self.objects.clear();
        self.current_object_id = None;
    }

    /// Registers a new object in the registry or updates an existing object.
    pub fn define_object(&mut self, id: usize, name: &str, bbox: Option<[f32; 4]>) -> usize {
        if let Some(obj) = self.objects.iter_mut().find(|o| o.id == id) {
            obj.name = String::from(name);
            obj.bbox = bbox;
            return id;
        }

        self.objects.push(TrackedObject {
            id,
            name: String::from(name),
            bbox,
            is_excluded: false,
        });
        id
    }

    /// Sets the currently active object ID (`None` for non-object moves e.g. wipe tower/travels).
    pub fn set_current_object(&mut self, id: Option<usize>) {
        self.current_object_id = id;
    }

    /// Excludes an object by numeric ID. Returns `true` if found.
    pub fn exclude_object_by_id(&mut self, id: usize) -> bool {
        if let Some(obj) = self.objects.iter_mut().find(|o| o.id == id) {
            obj.is_excluded = true;
            true
        } else {
            false
        }
    }

    /// Excludes an object by name. Returns `true` if found.
    pub fn exclude_object_by_name(&mut self, name: &str) -> bool {
        if let Some(obj) = self.objects.iter_mut().find(|o| o.name == name) {
            obj.is_excluded = true;
            true
        } else {
            false
        }
    }

    /// Un-cancels an object by numeric ID. Returns `true` if found.
    pub fn unexclude_object_by_id(&mut self, id: usize) -> bool {
        if let Some(obj) = self.objects.iter_mut().find(|o| o.id == id) {
            obj.is_excluded = false;
            true
        } else {
            false
        }
    }

    /// Checks if a specific object ID is marked as excluded.
    pub fn is_object_excluded(&self, id: usize) -> bool {
        self.objects
            .iter()
            .find(|o| o.id == id)
            .map(|o| o.is_excluded)
            .unwrap_or(false)
    }

    /// Checks if the currently active object is excluded.
    pub fn is_current_excluded(&self) -> bool {
        if let Some(id) = self.current_object_id {
            self.is_object_excluded(id)
        } else {
            false
        }
    }

    /// Checks whether an executive trajectory packet should be skipped because it belongs to an excluded object.
    pub fn should_skip_packet(&self, pkt: &VectraIrQuinticSplinePacket) -> bool {
        // 1. If currently inside an active excluded object, skip
        if self.is_current_excluded() {
            return true;
        }

        // 2. Spatial check: if packet midpoint falls inside the bounding box of any excluded object
        if !self.objects.is_empty() {
            let mid = pkt.eval_position(0.5);
            let px = mid[0];
            let py = mid[1];

            for obj in &self.objects {
                if obj.is_excluded {
                    if let Some([min_x, min_y, max_x, max_y]) = obj.bbox {
                        if px >= min_x && px <= max_x && py >= min_y && py <= max_y {
                            return true;
                        }
                    }
                }
            }
        }

        false
    }

    /// Parses an M486 or Klipper EXCLUDE_OBJECT command line and updates the registry.
    ///
    /// Supported formats:
    /// - `M486`: Status query
    /// - `M486 S<id>`: Set current object ID (`S-1` for none)
    /// - `M486 C<id>` / `M486 C`: Cancel/exclude object
    /// - `M486 U<id>`: Un-cancel object
    /// - `M486 D<id>`: Define object
    /// - `EXCLUDE_OBJECT NAME=<name>`: Klipper cancel syntax
    pub fn handle_m486(&mut self, line: &str) -> String {
        let trimmed = line.trim();
        let cmd = if let Some(stripped) = trimmed.strip_prefix('~') {
            stripped.trim()
        } else {
            trimmed
        };

        // Klipper syntax: EXCLUDE_OBJECT NAME=<name>
        if cmd.starts_with("EXCLUDE_OBJECT") {
            if let Some(pos) = cmd.find("NAME=") {
                let name = cmd[pos + 5..].split_ascii_whitespace().next().unwrap_or("");
                self.exclude_object_by_name(name);
                return format!("// Excluded object '{}'\r\nok\r\n", name);
            }
            if cmd.contains("CURRENT=1") {
                if let Some(id) = self.current_object_id {
                    self.exclude_object_by_id(id);
                    return format!("// Excluded current object ID {}\r\nok\r\n", id);
                }
            }
            return String::from("ok\r\n");
        }

        // Standard Marlin M486
        if let Some(stripped) = cmd.strip_prefix("M486") {
            let rest = stripped.trim();
            if rest.is_empty() {
                // Status query
                let total = self.objects.len();
                let excluded_count = self.objects.iter().filter(|o| o.is_excluded).count();
                return format!(
                    "// M486 Objects: {} defined, {} excluded, active: {:?}\r\nok\r\n",
                    total, excluded_count, self.current_object_id
                );
            }

            // M486 S<id>
            if let Some(s_arg) = rest.strip_prefix('S') {
                let id_str = s_arg.trim();
                if id_str == "-1" {
                    self.set_current_object(None);
                } else if let Ok(id) = id_str.parse::<usize>() {
                    self.set_current_object(Some(id));
                }
                return String::from("ok\r\n");
            }

            // M486 C or M486 C<id>
            if let Some(c_arg) = rest.strip_prefix('C') {
                let id_str = c_arg.trim();
                if id_str.is_empty() {
                    if let Some(curr) = self.current_object_id {
                        self.exclude_object_by_id(curr);
                    }
                } else if let Ok(id) = id_str.parse::<usize>() {
                    self.exclude_object_by_id(id);
                }
                return String::from("ok\r\n");
            }

            // M486 U<id>
            if let Some(u_arg) = rest.strip_prefix('U') {
                if let Ok(id) = u_arg.trim().parse::<usize>() {
                    self.unexclude_object_by_id(id);
                }
                return String::from("ok\r\n");
            }

            // M486 D<id> or M486 D
            if let Some(d_arg) = rest.strip_prefix('D') {
                let parts: Vec<&str> = d_arg.split_ascii_whitespace().collect();
                if !parts.is_empty() {
                    if let Ok(id) = parts[0].parse::<usize>() {
                        let name = if parts.len() > 1 { parts[1] } else { "obj" };
                        self.define_object(id, name, None);
                    } else {
                        let id = self.objects.len();
                        self.define_object(id, parts[0], None);
                    }
                }
                return String::from("ok\r\n");
            }

            return String::from("ok\r\n");
        }

        String::from("ok\r\n")
    }
}
