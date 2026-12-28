import type { Row } from "../../shared/api";

export type CollectionNode = {
  id: string;
  libraryId: string;
  key: string;
  parentId?: string;
  label: string;
};
export type TreeModel = {
  nodes: Map<string, CollectionNode>;
  parents: Map<string, string>;
  children: Map<string, string[]>;
  roots: string[];
};
export type VisibleTreeNode = CollectionNode & {
  depth: number;
  hasChildren: boolean;
  expanded: boolean;
  position: number;
  siblings: number;
};

export function collectionNodes(rows: Row[]): CollectionNode[] {
  return rows
    .filter((row) => row.key || row.id)
    .map((row) => {
      const key = String(row.key || row.id);
      const libraryId = String(
        row.libraryScope || row.libraryId || "personal-users-0",
      );
      const parent = row.parentKey || row.parentCollection;
      return {
        id: `${libraryId}:${key}`,
        key,
        libraryId,
        parentId:
          typeof parent === "string" && parent
            ? `${libraryId}:${parent}`
            : undefined,
        label: String(row.name || row.title || key),
      };
    });
}

export function createTreeModel(input: CollectionNode[]): TreeModel {
  const nodes = new Map<string, CollectionNode>();
  for (const node of input) if (!nodes.has(node.id)) nodes.set(node.id, node);
  const parents = new Map<string, string>();
  for (const node of nodes.values()) {
    if (node.parentId && node.parentId !== node.id && nodes.has(node.parentId))
      parents.set(node.id, node.parentId);
  }
  // Break one edge per cycle; iterative traversal also tolerates very deep trees.
  const settled = new Set<string>();
  for (const id of nodes.keys()) {
    const trail = new Set<string>();
    let cursor: string | undefined = id;
    while (cursor && !settled.has(cursor)) {
      if (trail.has(cursor)) {
        parents.delete(cursor);
        break;
      }
      trail.add(cursor);
      cursor = parents.get(cursor);
    }
    for (const visited of trail) settled.add(visited);
  }
  const children = new Map<string, string[]>(),
    roots: string[] = [];
  for (const node of nodes.values()) {
    const parent = parents.get(node.id);
    if (!parent) roots.push(node.id);
    else {
      const siblings = children.get(parent) || [];
      siblings.push(node.id);
      children.set(parent, siblings);
    }
  }
  return { nodes, parents, children, roots };
}

export function visibleTreeNodes(
  model: TreeModel,
  expandedIds: string[],
  query = "",
): VisibleTreeNode[] {
  const expanded = new Set(expandedIds),
    needle = query.trim().toLocaleLowerCase();
  const included = new Set<string>();
  if (needle) {
    for (const node of model.nodes.values()) {
      if (!node.label.toLocaleLowerCase().includes(needle)) continue;
      let cursor: string | undefined = node.id;
      while (cursor && !included.has(cursor)) {
        included.add(cursor);
        cursor = model.parents.get(cursor);
      }
    }
  }
  const eligible = (ids: string[]) =>
    needle ? ids.filter((id) => included.has(id)) : ids;
  const rows: VisibleTreeNode[] = [];
  const roots = eligible(model.roots);
  const stack = roots
    .map((id, index) => ({
      id,
      depth: 0,
      position: index + 1,
      siblings: roots.length,
    }))
    .reverse();
  while (stack.length) {
    const current = stack.pop()!;
    const node = model.nodes.get(current.id)!;
    const children = eligible(model.children.get(current.id) || []);
    const isExpanded =
      children.length > 0 && (needle ? true : expanded.has(node.id));
    rows.push({
      ...node,
      ...current,
      hasChildren: (model.children.get(node.id)?.length || 0) > 0,
      expanded: isExpanded,
    });
    if (isExpanded) {
      for (let index = children.length - 1; index >= 0; index--)
        stack.push({
          id: children[index],
          depth: current.depth + 1,
          position: index + 1,
          siblings: children.length,
        });
    }
  }
  return rows;
}

export function ancestorIds(model: TreeModel, id: string): string[] {
  const ancestors: string[] = [];
  let cursor = model.parents.get(id);
  while (cursor) {
    ancestors.push(cursor);
    cursor = model.parents.get(cursor);
  }
  return ancestors;
}
