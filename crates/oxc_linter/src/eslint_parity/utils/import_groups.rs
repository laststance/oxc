//! Groups of files that import each other, for `no-cycle` of `eslint-plugin-import`.
//!
//! A file can only be in a cycle with files of its own group. The original finds the groups with the
//! npm package `@rtsao/scc`.

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::{
    import_export_map::ExportMap,
    import_file::ImportContext,
    import_module::{Edge, group_by_path},
};

/// Number of the group of each file. A file without imports in a graph of its own has none.
pub type Groups = FxHashMap<Arc<str>, usize>;

impl ExportMap {
    /// What the file imports, by the path that it leads to.
    pub fn edges_by_path(&self, imports: &ImportContext) -> Vec<(Arc<str>, Vec<&Edge>)> {
        group_by_path(&self.edges, &self.path, imports)
    }
}

impl ImportContext<'_, '_> {
    /// Groups of all files that a file leads to.
    ///
    /// All files on the way share the result, as in the original. There, a file without imports gets
    /// the groups of a file that ESLint linted before. Here the order changes from run to run, so such
    /// a file never has any.
    pub fn groups_of(&self, path: &str) -> Arc<Groups> {
        let has_imports = self.export_map_at(path).is_some_and(|map| {
            let mut edges = map.edges.iter().filter(|edge| !edge.is_type_only);
            edges.any(|edge| edge.target.path(path, self).is_some())
        });
        if !has_imports {
            return Arc::default();
        }
        let is_typescript = self.ctx.source_type().is_typescript();
        let known = self.settings.groups.pin();
        if let Some(groups) = known.get(&(path.to_string(), is_typescript)) {
            return Arc::clone(groups);
        }
        let groups = Arc::new(self.find_groups(path));
        // The file itself is one of them
        for file in groups.keys() {
            known.insert((file.to_string(), is_typescript), Arc::clone(&groups));
        }
        groups
    }

    fn find_groups(&self, path: &str) -> Groups {
        // The graph, with the place of each file in the list
        let mut places: FxHashMap<Arc<str>, usize> = FxHashMap::default();
        let mut files: Vec<Arc<str>> = vec![Arc::from(path)];
        let mut targets: Vec<Vec<usize>> = vec![];
        places.insert(Arc::from(path), 0);
        let mut index = 0;
        while let Some(file) = files.get(index).cloned() {
            index += 1;
            let mut own = vec![];
            for (target, edges) in
                self.export_map_at(&file).iter().flat_map(|map| map.edges_by_path(self))
            {
                if edges.iter().all(|edge| edge.is_type_only) {
                    continue;
                }
                let place = *places.entry(Arc::clone(&target)).or_insert_with(|| {
                    files.push(target);
                    files.len() - 1
                });
                own.push(place);
            }
            targets.push(own);
        }
        let groups = strong_components(&targets);
        files.into_iter().zip(groups).collect()
    }
}

/// Port of the npm package `@rtsao/scc`: Tarjan's algorithm, without recursion, so that a long chain of
/// files does not end the program.
///
/// @param `targets` - For each file the places of the files that it imports.
///
/// @returns The number of the group of each file.
pub fn strong_components(targets: &[Vec<usize>]) -> Vec<usize> {
    const NONE: usize = usize::MAX;
    let mut order = vec![NONE; targets.len()];
    let mut low = vec![0; targets.len()];
    let mut group = vec![NONE; targets.len()];
    let mut open: Vec<usize> = vec![];
    let mut next = 0;
    let mut groups = 0;
    for root in 0..targets.len() {
        if order[root] != NONE {
            continue;
        }
        // A file, and how many of its imports are done
        let mut stack = vec![(root, 0)];
        while let Some(&mut (file, ref mut done)) = stack.last_mut() {
            if *done == 0 {
                order[file] = next;
                low[file] = next;
                next += 1;
                open.push(file);
            }
            if let Some(&target) = targets[file].get(*done) {
                *done += 1;
                if order[target] == NONE {
                    stack.push((target, 0));
                } else if group[target] == NONE {
                    low[file] = low[file].min(order[target]);
                }
                continue;
            }
            stack.pop();
            if let Some(&(parent, _)) = stack.last() {
                low[parent] = low[parent].min(low[file]);
            }
            if low[file] == order[file] {
                while let Some(member) = open.pop() {
                    group[member] = groups;
                    if member == file {
                        break;
                    }
                }
                groups += 1;
            }
        }
    }
    group
}

#[test]
fn test() {
    crate::eslint_parity::port_cases::test("import_groups");
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn files_that_import_each_other_share_a_group() {
        // 0 → 1 → 2 → 0 is a cycle, 3 only imports one of its files
        let groups = strong_components(&[vec![1], vec![2], vec![0], vec![1, 4], vec![]]);
        assert_eq!(groups[0], groups[1]);
        assert_eq!(groups[1], groups[2]);
        assert_ne!(groups[0], groups[3]);
        assert_ne!(groups[3], groups[4]);
    }
}
