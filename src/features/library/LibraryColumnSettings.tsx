import { Button } from "../../shared/ui";
import { libraryColumns, libraryColumnWidth, libraryTablePreferences, moveLibraryColumn, type LibraryTablePreferences } from "./table-model";

export default function LibraryColumnSettings({ preferences, onChange, disabled = false }: { preferences: LibraryTablePreferences; onChange: (value: LibraryTablePreferences) => void; disabled?: boolean }) {
  return <div className="library-column-settings">
    {preferences.columns.map((id, index) => {
      const column = libraryColumns.find(column => column.id === id)!;
      return <div className="library-column-setting" key={id}>
        <label><input type="checkbox" disabled={disabled || id === "title"} checked={!preferences.hidden.includes(id)} onChange={event => onChange({ ...preferences, hidden: event.target.checked ? preferences.hidden.filter(hidden => hidden !== id) : [...preferences.hidden, id] })} />{column.label}</label>
        <label className="library-column-width-label"><span>宽度</span><input key={`${id}-${preferences.widths[id]}`} type="number" aria-label={`${column.label}列宽`} min={id === "title" ? 180 : 72} max={1000} step={8} disabled={disabled} defaultValue={preferences.widths[id] || column.width} onBlur={event => { const width = libraryColumnWidth(id, event.target.value ? Number(event.target.value) : undefined); event.target.value = String(width); onChange({ ...preferences, widths: { ...preferences.widths, [id]: width } }); }} /></label>
        <button type="button" aria-label={`向前移动${column.label}列`} disabled={disabled || index === 0} onClick={() => onChange(moveLibraryColumn(preferences, id, -1))}>↑</button>
        <button type="button" aria-label={`向后移动${column.label}列`} disabled={disabled || index === preferences.columns.length - 1} onClick={() => onChange(moveLibraryColumn(preferences, id, 1))}>↓</button>
      </div>;
    })}
    <Button small disabled={disabled} onClick={() => onChange(libraryTablePreferences())}>恢复默认列</Button>
  </div>;
}
