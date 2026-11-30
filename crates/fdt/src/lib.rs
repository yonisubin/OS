//! A small, allocation-free parser for flattened device trees (DTB),
//! as passed to the kernel by OpenSBI / QEMU.

#![no_std]

const MAGIC: u32 = 0xd00d_feed;
const TOK_BEGIN_NODE: u32 = 1;
const TOK_END_NODE: u32 = 2;
const TOK_PROP: u32 = 3;
const TOK_NOP: u32 = 4;
const TOK_END: u32 = 9;
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    BadMagic,
    Truncated,
    BadStructure,
}

fn be32(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off + 4)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn align4(x: usize) -> usize {
    (x + 3) & !3
}

/// A parsed device tree blob.
#[derive(Clone, Copy)]
pub struct Fdt<'a> {
    data: &'a [u8],
    structs: &'a [u8],
    strings: &'a [u8],
}

impl<'a> Fdt<'a> {
    /// Parses a DTB from a byte slice.
    pub fn new(data: &'a [u8]) -> Result<Self, Error> {
        if be32(data, 0).ok_or(Error::Truncated)? != MAGIC {
            return Err(Error::BadMagic);
        }
        let total = be32(data, 4).ok_or(Error::Truncated)? as usize;
        let off_struct = be32(data, 8).ok_or(Error::Truncated)? as usize;
        let off_strings = be32(data, 12).ok_or(Error::Truncated)? as usize;
        let size_strings = be32(data, 32).ok_or(Error::Truncated)? as usize;
        let size_struct = be32(data, 36).ok_or(Error::Truncated)? as usize;
        let data = data.get(..total).ok_or(Error::Truncated)?;
        let structs = data
            .get(off_struct..off_struct + size_struct)
            .ok_or(Error::Truncated)?;
        let strings = data
            .get(off_strings..off_strings + size_strings)
            .ok_or(Error::Truncated)?;
        Ok(Fdt {
            data,
            structs,
            strings,
        })
    }

    /// Parses a DTB located at a raw address.
    ///
    /// # Safety
    /// `ptr` must point to a valid, readable DTB that lives for `'static`.
    pub unsafe fn from_ptr(ptr: *const u8) -> Result<Fdt<'static>, Error> {
        // SAFETY: the caller guarantees the header is readable.
        let header = unsafe { core::slice::from_raw_parts(ptr, 40) };
        if be32(header, 0) != Some(MAGIC) {
            return Err(Error::BadMagic);
        }
        let total = be32(header, 4).ok_or(Error::Truncated)? as usize;
        // SAFETY: the caller guarantees `total` bytes are readable.
        Fdt::new(unsafe { core::slice::from_raw_parts(ptr, total) })
    }

    /// Total size of the blob in bytes.
    pub fn total_size(&self) -> usize {
        self.data.len()
    }

    fn string(&self, off: usize) -> &'a str {
        let s = self.strings.get(off..).unwrap_or(&[]);
        let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        core::str::from_utf8(&s[..end]).unwrap_or("")
    }

    /// Iterates over all nodes in document order.
    pub fn nodes(&self) -> NodeIter<'a> {
        NodeIter {
            fdt: *self,
            pos: 0,
            depth: 0,
            cells: [(2, 1); MAX_DEPTH + 1],
            done: false,
        }
    }

    /// First node whose `compatible` list contains `compat`.
    pub fn find_compatible(&self, compat: &str) -> Option<Node<'a>> {
        self.nodes().find(|n| n.is_compatible(compat))
    }

    /// All nodes whose `compatible` list contains `compat`.
    pub fn all_compatible<'s>(&self, compat: &'s str) -> impl Iterator<Item = Node<'a>> + 's
    where
        'a: 's,
    {
        self.nodes().filter(move |n| n.is_compatible(compat))
    }

    /// Finds a node by absolute path, e.g. `/chosen` or `/cpus`. Components
    /// may omit the unit address (`/memory` matches `/memory@80000000`).
    pub fn find_path(&self, path: &str) -> Option<Node<'a>> {
        let mut want = path.split('/').filter(|c| !c.is_empty()).peekable();
        if want.peek().is_none() {
            return self.nodes().next();
        }
        let mut matched = 0usize; // number of path components matched
        let mut comps: [&str; MAX_DEPTH] = [""; MAX_DEPTH];
        let mut n = 0;
        for c in path.split('/').filter(|c| !c.is_empty()) {
            if n == MAX_DEPTH {
                return None;
            }
            comps[n] = c;
            n += 1;
        }
        for node in self.nodes() {
            let d = node.depth();
            if d == 0 {
                continue;
            }
            if d > matched + 1 {
                continue;
            }
            matched = matched.min(d - 1);
            if node_name_matches(node.name(), comps[d - 1]) {
                matched = d;
                if d == n {
                    return Some(node);
                }
            }
        }
        None
    }

    /// The `/chosen/bootargs` string, if any.
    pub fn bootargs(&self) -> Option<&'a str> {
        self.find_path("/chosen")?.prop_str("bootargs")
    }

    /// The first RAM region from the `/memory` node: (base, size).
    pub fn memory(&self) -> Option<(u64, u64)> {
        self.nodes()
            .find(|n| n.prop_str("device_type") == Some("memory"))?
            .reg()
            .next()
    }

    /// `timebase-frequency` of `/cpus` (ticks per second of the `time` CSR).
    pub fn timebase_frequency(&self) -> Option<u32> {
        self.find_path("/cpus")?.prop_u32("timebase-frequency")
    }
}

fn node_name_matches(name: &str, want: &str) -> bool {
    if name == want {
        return true;
    }
    !want.contains('@') && name.split('@').next() == Some(want)
}

/// Iterator over the nodes of a device tree.
pub struct NodeIter<'a> {
    fdt: Fdt<'a>,
    pos: usize,
    depth: usize,
    /// cells[d] = (#address-cells, #size-cells) that apply to children of a
    /// node at depth d-1, i.e. to nodes at depth d.
    cells: [(u32, u32); MAX_DEPTH + 1],
    done: bool,
}

impl<'a> Iterator for NodeIter<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        let s = self.fdt.structs;
        while !self.done {
            let tok = be32(s, self.pos)?;
            self.pos += 4;
            match tok {
                TOK_BEGIN_NODE => {
                    let rest = s.get(self.pos..)?;
                    let len = rest.iter().position(|&b| b == 0)?;
                    let name = core::str::from_utf8(&rest[..len]).unwrap_or("");
                    self.pos = align4(self.pos + len + 1);
                    let depth = self.depth;
                    let node = Node {
                        fdt: self.fdt,
                        name,
                        props_off: self.pos,
                        depth,
                        cells: self.cells[depth.min(MAX_DEPTH)],
                    };
                    // Cells for this node's children.
                    if depth < MAX_DEPTH {
                        let a = node.prop_u32("#address-cells").unwrap_or(2);
                        let sz = node.prop_u32("#size-cells").unwrap_or(1);
                        self.cells[depth + 1] = (a, sz);
                    }
                    self.depth += 1;
                    return Some(node);
                }
                TOK_END_NODE => {
                    self.depth = self.depth.checked_sub(1)?;
                }
                TOK_PROP => {
                    let len = be32(s, self.pos)? as usize;
                    self.pos = align4(self.pos + 8 + len);
                }
                TOK_NOP => {}
                TOK_END => self.done = true,
                _ => self.done = true,
            }
        }
        None
    }
}

/// A device tree node.
#[derive(Clone, Copy)]
pub struct Node<'a> {
    fdt: Fdt<'a>,
    name: &'a str,
    props_off: usize,
    depth: usize,
    cells: (u32, u32),
}

/// A property: name and raw big-endian value.
#[derive(Clone, Copy, Debug)]
pub struct Prop<'a> {
    pub name: &'a str,
    pub value: &'a [u8],
}

impl<'a> Node<'a> {
    /// Node name including unit address (`uart@10000000`); `""` for root.
    pub fn name(&self) -> &'a str {
        self.name
    }

    /// Depth in the tree (root = 0).
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// Iterates over this node's properties.
    pub fn props(&self) -> PropIter<'a> {
        PropIter {
            fdt: self.fdt,
            pos: self.props_off,
        }
    }

    pub fn prop(&self, name: &str) -> Option<&'a [u8]> {
        self.props().find(|p| p.name == name).map(|p| p.value)
    }

    pub fn prop_u32(&self, name: &str) -> Option<u32> {
        be32(self.prop(name)?, 0)
    }

    pub fn prop_str(&self, name: &str) -> Option<&'a str> {
        let v = self.prop(name)?;
        let end = v.iter().position(|&b| b == 0).unwrap_or(v.len());
        core::str::from_utf8(&v[..end]).ok()
    }

    /// Whether the `compatible` string list contains `compat`.
    pub fn is_compatible(&self, compat: &str) -> bool {
        match self.prop("compatible") {
            Some(v) => v
                .split(|&b| b == 0)
                .any(|s| !s.is_empty() && s == compat.as_bytes()),
            None => false,
        }
    }

    /// The `reg` property as (address, size) pairs.
    pub fn reg(&self) -> RegIter<'a> {
        RegIter {
            data: self.prop("reg").unwrap_or(&[]),
            pos: 0,
            addr_cells: self.cells.0,
            size_cells: self.cells.1,
        }
    }

    /// First cell of the `interrupts` property (the IRQ number on PLIC-based
    /// platforms).
    pub fn interrupt(&self) -> Option<u32> {
        self.prop_u32("interrupts")
    }
}

/// Iterator over a node's properties.
pub struct PropIter<'a> {
    fdt: Fdt<'a>,
    pos: usize,
}

impl<'a> Iterator for PropIter<'a> {
    type Item = Prop<'a>;

    fn next(&mut self) -> Option<Prop<'a>> {
        let s = self.fdt.structs;
        loop {
            let tok = be32(s, self.pos)?;
            match tok {
                TOK_PROP => {
                    let len = be32(s, self.pos + 4)? as usize;
                    let nameoff = be32(s, self.pos + 8)? as usize;
                    let value = s.get(self.pos + 12..self.pos + 12 + len)?;
                    self.pos = align4(self.pos + 12 + len);
                    return Some(Prop {
                        name: self.fdt.string(nameoff),
                        value,
                    });
                }
                TOK_NOP => self.pos += 4,
                _ => return None,
            }
        }
    }
}

/// Iterator over `reg` entries.
pub struct RegIter<'a> {
    data: &'a [u8],
    pos: usize,
    addr_cells: u32,
    size_cells: u32,
}

impl RegIter<'_> {
    fn read(&mut self, cells: u32) -> Option<u64> {
        let mut v: u64 = 0;
        for _ in 0..cells {
            v = (v << 32) | be32(self.data, self.pos)? as u64;
            self.pos += 4;
        }
        Some(v)
    }
}

impl Iterator for RegIter<'_> {
    type Item = (u64, u64);

    fn next(&mut self) -> Option<(u64, u64)> {
        if self.pos >= self.data.len() {
            return None;
        }
        let a = self.read(self.addr_cells)?;
        let s = self.read(self.size_cells)?;
        Some((a, s))
    }
}
