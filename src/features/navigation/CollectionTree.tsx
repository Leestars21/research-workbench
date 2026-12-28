import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Icon, IconButton } from "../../shared/ui";
import {
  ancestorIds,
  createTreeModel,
  visibleTreeNodes,
  type CollectionNode,
} from "./tree-model";

export type CollectionTreeProps = {
  nodes: CollectionNode[];
  selectedId?: string;
  expandedIds: string[];
  onExpandedChange: (ids: string[]) => void;
  onSelect: (node: CollectionNode) => void;
};
const rowHeight = 28;
export default function CollectionTree({
  nodes,
  selectedId,
  expandedIds,
  onExpandedChange,
  onSelect,
}: CollectionTreeProps) {
  const [query, setQuery] = useState(""),
    [focusedId, setFocusedId] = useState(selectedId || ""),
    [scrollTop, setScrollTop] = useState(0),
    [height, setHeight] = useState(180);
  const container = useRef<HTMLDivElement>(null),
    prefix = useId();
  const model = useMemo(() => createTreeModel(nodes), [nodes]);
  const rows = useMemo(
    () => visibleTreeNodes(model, expandedIds, query),
    [model, expandedIds, query],
  );
  const indexById = useMemo(
    () => new Map(rows.map((row, index) => [row.id, index])),
    [rows],
  );
  const virtual = rows.length > 300;
  const first = virtual
    ? Math.max(0, Math.floor(scrollTop / rowHeight) - 6)
    : 0;
  const last = virtual
    ? Math.min(rows.length, first + Math.ceil(height / rowHeight) + 12)
    : rows.length;
  const rendered = rows.slice(first, last);
  const actualFocus = indexById.has(focusedId)
    ? focusedId
    : ancestorIds(model, focusedId).find((id) => indexById.has(id)) ||
      rows[0]?.id;
  const itemDomId = (id: string) => `${prefix}-${encodeURIComponent(id)}`;

  useLayoutEffect(() => {
    const element = container.current;
    if (!element) return;
    const observer = new ResizeObserver(() => setHeight(element.clientHeight));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  useLayoutEffect(() => {
    const element = container.current,
      index = actualFocus ? indexById.get(actualFocus) : undefined;
    if (!element || index === undefined || document.activeElement !== element)
      return;
    const top = index * rowHeight;
    if (top < element.scrollTop) element.scrollTop = top;
    else if (top + rowHeight > element.scrollTop + element.clientHeight)
      element.scrollTop = top + rowHeight - element.clientHeight;
    setScrollTop(element.scrollTop);
  }, [actualFocus, indexById]);

  function toggle(id: string) {
    if (query) return;
    setFocusedId(id);
    onExpandedChange(
      expandedIds.includes(id)
        ? expandedIds.filter((value) => value !== id)
        : [...expandedIds, id],
    );
  }
  return (
    <div className="collection-browser">
      <div className="collection-controls">
        <div className="collection-filter">
          <Icon name="search" size={13} />
          <input
            aria-label="搜索文献分类"
            placeholder="查找分类"
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setScrollTop(0);
              if (container.current) container.current.scrollTop = 0;
            }}
          />
        </div>
        <IconButton
          label="展开全部分类"
          icon="plus"
          disabled={Boolean(query) || !model.children.size}
          onClick={() => onExpandedChange([...model.children.keys()])}
        />
        <IconButton
          label="折叠全部分类"
          icon="panel"
          disabled={Boolean(query) || !expandedIds.length}
          onClick={() => onExpandedChange([])}
        />
      </div>
      <div
        className="interactive-collection-tree"
        ref={container}
        role="tree"
        aria-label="Zotero 文献分类"
        tabIndex={0}
        aria-activedescendant={
          actualFocus && rendered.some((row) => row.id === actualFocus)
            ? itemDomId(actualFocus)
            : undefined
        }
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
        onKeyDown={(event) => {
          if (!actualFocus) return;
          const index = indexById.get(actualFocus) || 0,
            current = rows[index];
          let next: string | undefined;
          if (event.key === "ArrowDown")
            next = rows[Math.min(rows.length - 1, index + 1)].id;
          else if (event.key === "ArrowUp")
            next = rows[Math.max(0, index - 1)].id;
          else if (event.key === "Home") next = rows[0].id;
          else if (event.key === "End") next = rows.at(-1)?.id;
          else if (event.key === "ArrowRight") {
            if (current.hasChildren && !current.expanded && !query)
              toggle(current.id);
            else if (current.expanded) next = rows[index + 1]?.id;
          } else if (event.key === "ArrowLeft") {
            if (current.expanded && !query) toggle(current.id);
            else next = model.parents.get(current.id);
          } else if (event.key === "Enter" || event.key === " ")
            onSelect(current);
          else return;
          event.preventDefault();
          event.stopPropagation();
          if (next) setFocusedId(next);
        }}
      >
        <div
          role="none"
          style={
            virtual
              ? { height: rows.length * rowHeight, position: "relative" }
              : undefined
          }
        >
          {rendered.map((node, index) => (
            <div
              key={node.id}
              id={itemDomId(node.id)}
              className={`collection-node${selectedId === node.id ? " selected" : ""}${actualFocus === node.id ? " focused" : ""}`}
              role="treeitem"
              aria-label={node.label}
              aria-level={node.depth + 1}
              aria-posinset={node.position}
              aria-setsize={node.siblings}
              aria-selected={selectedId === node.id}
              aria-expanded={node.hasChildren ? node.expanded : undefined}
              style={{
                paddingLeft: 5 + Math.min(node.depth, 12) * 13,
                ...(virtual
                  ? {
                      position: "absolute",
                      top: (first + index) * rowHeight,
                      left: 0,
                      right: 0,
                    }
                  : {}),
              }}
            >
              {node.hasChildren ? (
                <button
                  type="button"
                  className="collection-arrow"
                  tabIndex={-1}
                  aria-label={`${node.expanded ? "折叠" : "展开"} ${node.label}`}
                  disabled={Boolean(query)}
                  onClick={() => {
                    container.current?.focus();
                    toggle(node.id);
                  }}
                >
                  <Icon
                    name={node.expanded ? "chevronDown" : "chevron"}
                    size={12}
                  />
                </button>
              ) : (
                <span className="collection-arrow-spacer" />
              )}
              <button
                type="button"
                className="collection-name"
                tabIndex={-1}
                title={node.label}
                onClick={() => {
                  container.current?.focus();
                  setFocusedId(node.id);
                  onSelect(node);
                }}
              >
                <Icon name="folder" size={13} />
                <span>{node.label}</span>
              </button>
            </div>
          ))}
        </div>
        {!rows.length && (
          <p className="sidebar-empty">
            {query ? "没有匹配的分类" : "未读取到文献分类"}
          </p>
        )}
      </div>
      {query && (
        <p className="collection-filter-note">
          匹配分类及其父级已临时展开；清空搜索恢复原布局。
        </p>
      )}
    </div>
  );
}
