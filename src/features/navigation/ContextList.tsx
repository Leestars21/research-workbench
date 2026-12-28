import { useMemo, useState } from "react";
import { Button, Icon, SearchBox, type IconName } from "../../shared/ui";

export type ContextListItem = {
  id: string;
  title: string;
  description?: string;
  status?: string;
  icon?: IconName;
};
export default function ContextList({
  items,
  selectedId,
  onSelect,
  emptyLabel,
  searchLabel = "搜索当前列表",
  navigation = false,
  onCreate,
}: {
  items: ContextListItem[];
  selectedId?: string;
  onSelect: (id: string) => void;
  emptyLabel: string;
  searchLabel?: string;
  navigation?: boolean;
  onCreate?: () => void;
}) {
  const [query, setQuery] = useState("");
  const visible = useMemo(
    () => {
      if (navigation) return items;
      return items.filter((item) =>
        `${item.title} ${item.description || ""}`
          .toLocaleLowerCase()
          .includes(query.toLocaleLowerCase()),
      );
    },
    [items, navigation, query],
  );
  return (
    <div className={`context-record-list${navigation ? " context-record-navigation" : ""}`}>
      {(!navigation || onCreate) && (
        <div className="context-record-controls">
          {!navigation && (
            <SearchBox
              label={searchLabel}
              placeholder={searchLabel}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              onClear={() => setQuery("")}
            />
          )}
          {onCreate && (
            <Button small icon="plus" onClick={onCreate}>
              新建
            </Button>
          )}
        </div>
      )}
      <div
        className="context-record-scroll"
        role="list"
        aria-label={searchLabel}
      >
        {visible.map((item) => (
          <div role="listitem" key={item.id}>
            <button
              type="button"
              className={`context-record${item.id === selectedId ? " selected" : ""}`}
              onClick={() => onSelect(item.id)}
            >
              <Icon name={item.icon || "file"} size={16} />
              <span>
                <strong>{item.title}</strong>
                {item.description && <small>{item.description}</small>}
                {item.status && (
                  <span className="context-record-status">{item.status}</span>
                )}
              </span>
            </button>
          </div>
        ))}
        {!visible.length && (
          <p className="sidebar-empty">
            {query ? "没有匹配的结果" : emptyLabel}
          </p>
        )}
      </div>
    </div>
  );
}
