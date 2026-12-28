import { useMemo } from "react";
import { paperId, paperTitle, type Row } from "../../shared/api";
import { readingStates } from "../../shared/workspace";
import {
  Button,
  Icon,
  IconButton,
  SearchBox,
  StatusIndicator,
} from "../../shared/ui";
import CollectionTree from "./CollectionTree";
import { collectionNodes } from "./tree-model";

export type LibrarySidebarProps = {
  collections: Row[];
  collectionKey: string;
  collectionId?: string;
  expandedIds: string[];
  onExpandedChange: (ids: string[]) => void;
  onCollection: (key: string, libraryId?: string) => void;
  query: string;
  onQuery: (value: string) => void;
  onSearch: () => void;
  papers: Row[];
  total: number;
  offset: number;
  onPage: (offset: number) => void;
  selectedPaperId?: string;
  checkedIds: string[];
  onTogglePaper: (id: string) => void;
  onOpenPaper: (paper: Row) => void;
  onRefresh: () => void;
  triage: string;
  onTriage: (status: string) => void;
  includeSubcollections: boolean;
  onIncludeSubcollections: (enabled: boolean) => void;
  loading?: boolean;
  refreshing?: boolean;
  error?: string;
  onCompare?: () => void;
  collectionsOnly?: boolean;
};
export default function LibrarySidebar(props: LibrarySidebarProps) {
  const nodes = useMemo(
    () => collectionNodes(props.collections),
    [props.collections],
  );
  const selectedCollection = nodes.find((node) =>
    props.collectionId
      ? node.id === props.collectionId
      : node.key === props.collectionKey,
  );
  const pageSize = 50;
  return (
    <div className={`library-sidebar${props.collectionsOnly ? " collections-only" : ""}`}>
      <div className="library-sidebar-search">
        <SearchBox
          label="搜索文献"
          placeholder="标题、作者、DOI"
          value={props.query}
          onChange={(event) => props.onQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") props.onSearch();
          }}
          onClear={() => props.onQuery("")}
        />
        <IconButton label="搜索文献" icon="search" onClick={props.onSearch} />
        <IconButton label="刷新文献库" icon="refresh" disabled={props.refreshing} aria-busy={props.refreshing || undefined} className={props.refreshing ? "library-refresh is-refreshing" : "library-refresh"} onClick={props.onRefresh} />
      </div>
      <section className="sidebar-collections" aria-label="文献库与分类">
        <button
          type="button"
          className={`all-papers-button${!props.collectionKey ? " selected" : ""}`}
          onClick={() => props.onCollection("")}
        >
          <Icon name="reading" size={14} />
          全部文献
        </button>
        <CollectionTree
          nodes={nodes}
          selectedId={selectedCollection?.id}
          expandedIds={props.expandedIds}
          onExpandedChange={props.onExpandedChange}
          onSelect={(node) => props.onCollection(node.key, node.libraryId)}
        />
      </section>
      <div className="library-scope-controls">
        <label>
          <input
            type="checkbox"
            checked={props.includeSubcollections}
            onChange={(event) =>
              props.onIncludeSubcollections(event.target.checked)
            }
          />
          包含子分类
        </label>
        <select
          aria-label="筛选阅读状态"
          value={props.triage}
          onChange={(event) => props.onTriage(event.target.value)}
        >
          <option value="">全部阅读状态</option>
          {Object.entries(readingStates).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </div>
      {!props.collectionsOnly && <section className="sidebar-papers" aria-label="当前分类文献">
        <div className="sidebar-section-heading">
          <span>
            {props.triage
              ? readingStates[props.triage]
              : selectedCollection?.label || "全部文献"}
          </span>
          <small>{props.total} 篇</small>
        </div>
        {props.loading && (
          <div className="sidebar-loading">
            <StatusIndicator status="loading" label="正在读取文献…" />
          </div>
        )}
        {props.error && (
          <p className="sidebar-error" role="alert">
            {props.error}
          </p>
        )}
        <div className="sidebar-paper-scroll" role="list" aria-label="论文列表">
          {props.papers.map((paper) => (
            <div
              role="listitem"
              className={`sidebar-paper${paperId(paper) === props.selectedPaperId ? " selected" : ""}`}
              key={paperId(paper)}
            >
              <input
                aria-label={`选择 ${paperTitle(paper)}`}
                type="checkbox"
                checked={props.checkedIds.includes(paperId(paper))}
                onChange={() => props.onTogglePaper(paperId(paper))}
              />
              <button
                type="button"
                title={paperTitle(paper)}
                onClick={() => props.onOpenPaper(paper)}
              >
                <strong>{paperTitle(paper)}</strong>
                <small>
                  {paper.year || "年份未提供"}
                  {paper.authors?.length
                    ? ` · ${typeof paper.authors[0] === "string" ? paper.authors[0] : paper.authors[0]?.name || ""}`
                    : ""}
                </small>
              </button>
            </div>
          ))}
          {!props.papers.length && !props.loading && (
            <p className="sidebar-empty">
              {props.query
                ? "没有匹配的文献，试试更短的关键词。"
                : "选择分类，或从菜单打开本地 PDF。"}
            </p>
          )}
        </div>
        <div className="sidebar-pagination">
          <IconButton
            label="上一页文献"
            icon="arrowLeft"
            disabled={props.offset === 0 || props.loading}
            onClick={() => props.onPage(Math.max(0, props.offset - pageSize))}
          />
          <span>
            {props.papers.length
              ? `${props.offset + 1}–${props.offset + props.papers.length}`
              : "0"}{" "}
            / {props.total}
          </span>
          <IconButton
            label="下一页文献"
            icon="arrowRight"
            disabled={
              props.offset + props.papers.length >= props.total || props.loading
            }
            onClick={() => props.onPage(props.offset + pageSize)}
          />
        </div>
      </section>}
      {props.onCompare && (
        <div className="sidebar-selection">
          <span>{props.checkedIds.length} 篇已选</span>
          <Button
            small
            disabled={!props.checkedIds.length}
            onClick={props.onCompare}
          >
            比较论文
          </Button>
        </div>
      )}
    </div>
  );
}
