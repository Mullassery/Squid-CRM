"use client";

import { useEffect, useMemo, useState } from "react";
import Link from "next/link";
import { usePathname, useSearchParams } from "next/navigation";
import {
  countRules, crm, displayValue, objectInfo, recordHref,
  type CrmField, type Filter, type Group, type Row, type SavedView, type ViewDefinition,
} from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import type { JsonObject, JsonValue } from "@/lib/types";
import { useAsyncData } from "@/hooks/useAsyncData";
import { useCrm, useFields } from "@/hooks/useCrm";
import { FieldInput, FieldValue } from "./fields";
import { asGroup, FieldSelect, FilterBuilder, finished } from "./filter-builder";
import { ImportDialog } from "./import-dialog";
import { RecordDialog } from "./record-dialog";
import { RecordSummary } from "./record-summary";
import { Alert, Button, EmptyState, IconButton, Modal, PageHeader, Spinner } from "./ui";
import { AssistFilter } from "./assist";
import { Icon } from "./icons";

const PAGE = 50;
const rule = (field: string, operator: string, value?: JsonValue): Filter => ({ field, operator, ...(value === undefined ? {} : { value }) });
const all = (...conditions: Filter[]): Filter => ({ op: "and", conditions });

/** Starting points every workspace has. Saved views come after them. */
function presets(object: string): { key: string; name: string; definition: ViewDefinition }[] {
  const stale = rule("lastActivityAt", "notInLastDays", 30);
  const items: Record<string, [string, ViewDefinition][]> = {
    lead: [
      ["Open leads", { filter: rule("status", "in", ["NEW", "CONTACTED", "QUALIFIED"]) }],
      ["My leads", { filter: all(rule("ownerId", "eq", "me"), rule("status", "in", ["NEW", "CONTACTED", "QUALIFIED"])) }],
      ["No activity for 30 days", { filter: all(rule("status", "in", ["NEW", "CONTACTED", "QUALIFIED"]), stale) }],
      ["Waiting for an answer", { filter: all(rule("status", "in", ["NEW", "CONTACTED", "QUALIFIED"]), rule("respondBy", "isNotEmpty"), rule("firstResponseAt", "isEmpty")), sort: [{ field: "respondBy" }] }],
    ],
    person: [
      ["No activity for 30 days", { filter: stale }],
      ["Customers", { filter: rule("lifecycleStage", "in", ["CUSTOMER"]) }],
    ],
    company: [
      ["My companies", { filter: rule("accountOwnerId", "eq", "me") }],
      ["With open deals", { filter: rule("openDealCount", "gt", 0) }],
      ["Customers with overdue tasks", { filter: all(rule("wonDealCount", "gt", 0), rule("overdueTaskCount", "gt", 0)) }],
    ],
    opportunity: [
      ["Open deals", { filter: rule("stageKind", "in", ["OPEN"]) }],
      ["My open deals", { filter: all(rule("stageKind", "in", ["OPEN"]), rule("ownerId", "eq", "me")) }],
      ["Closing this quarter", { filter: all(rule("stageKind", "in", ["OPEN"]), rule("closeDate", "period", "thisQuarter")), sort: [{ field: "closeDate" }] }],
    ],
    task: [
      ["Open tasks", { filter: rule("status", "notIn", ["DONE"]), sort: [{ field: "dueAt" }] }],
      ["My open tasks", { filter: all(rule("status", "notIn", ["DONE"]), rule("assigneeId", "eq", "me")), sort: [{ field: "dueAt" }] }],
      ["Overdue", { filter: rule("overdue", "eq", true), sort: [{ field: "dueAt" }] }],
    ],
  };
  return [{ key: "all", name: "All", definition: {} }, ...(items[object] ?? []).map(([name, definition], i) => ({ key: `preset-${i}`, name, definition }))];
}

function readFilter(raw: string | null): Filter | null {
  if (!raw) return null;
  try {
    return JSON.parse(raw) as Filter;
  } catch {
    return null;
  }
}

export function RecordsView({ object, title, singular: one, description }: { object: string; title?: string; singular?: string; description?: string }) {
  const info = objectInfo(object);
  const plural = title ?? info?.labelPlural ?? object;
  const singular = one ?? info?.label ?? plural;
  const pathname = usePathname();
  const params = useSearchParams();
  const { config, notify, attempt, version, changed, favorites, toggleFavorite } = useCrm();
  const { data: fields, error: fieldsError } = useFields(object);
  const viewsState = useAsyncData(() => crm.views(object), [object]);
  const builtIn = useMemo(() => presets(object), [object]);

  const linked = readFilter(params.get("filter"));
  const [viewKey, setViewKey] = useState<string>(params.get("view") ?? (linked ? "linked" : "all"));
  const [view, setView] = useState<ViewDefinition>(linked ? { filter: linked } : {});
  const [offset, setOffset] = useState(0);
  const [search, setSearch] = useState("");
  const [panel, setPanel] = useState<"filter" | "columns" | null>(null);
  const [selected, setSelected] = useState<string[]>([]);
  const [preview, setPreview] = useState<Row | null>(null);
  const [creating, setCreating] = useState(params.get("new") === "1");
  const [importing, setImporting] = useState(false);
  const [saving, setSaving] = useState<"new" | "rename" | null>(null);
  const [exporting, setExporting] = useState(false);

  const saved = viewsState.data?.find((v) => v.id === viewKey);
  // A view named in the address is applied once it has loaded.
  const wantedView = params.get("view");
  useEffect(() => {
    const found = viewsState.data?.find((v) => v.id === wantedView);
    if (found) setView(found.definition);
  }, [viewsState.data, wantedView]);
  useEffect(() => {
    const timer = setTimeout(() => {
      setView((v) => ((v.search ?? "") === search ? v : { ...v, search: search || undefined }));
      setOffset(0);
    }, 250);
    return () => clearTimeout(timer);
  }, [search]);

  const columns = useMemo(() => {
    const known = new Map((fields ?? []).filter((f) => !f.filterOnly).map((f) => [f.key, f]));
    const wanted = view.columns?.length
      ? view.columns
      : (info?.columns ?? (fields ?? []).filter((f) => f.custom || f.key === "createdAt").slice(0, 7).map((f) => f.key));
    return wanted.map((key) => known.get(key)).filter((f): f is CrmField => Boolean(f));
  }, [fields, view.columns, info]);
  const query: ViewDefinition = {
    filter: finished(view.filter),
    sort: view.sort ?? [],
    groupBy: view.groupBy || undefined,
    columns: [...new Set([...columns.map((c) => c.key), ...(view.groupBy ? [view.groupBy] : [])])],
    search: view.search || undefined,
    archived: view.archived ?? false,
  };
  const signature = JSON.stringify(query);
  const state = useAsyncData(
    async () => (fields ? crm.query(object, { ...query, limit: PAGE, offset }) : null),
    [object, Boolean(fields), signature, offset, version],
  );
  const { data, loading, error } = state;
  const records = data?.records ?? [];
  const labels = data?.labels ?? {};
  useEffect(() => setSelected([]), [signature, offset]);

  const base = saved?.definition ?? builtIn.find((p) => p.key === viewKey)?.definition ?? {};
  const strip = (v: ViewDefinition) => JSON.stringify([finished(v.filter) ?? null, v.sort ?? [], v.groupBy || null, v.columns ?? [], v.search || null, v.archived ?? false]);
  const dirty = strip(view) !== strip(base);

  const change = (next: Partial<ViewDefinition>) => {
    setView((v) => ({ ...v, ...next }));
    setOffset(0);
  };
  function open(key: string, definition: ViewDefinition) {
    setViewKey(key);
    setView(definition);
    setSearch(definition.search ?? "");
    setOffset(0);
    setPanel(null);
    // Saved views have an address that can be shared; the built-in ones do not need one.
    const isSaved = key !== "all" && !key.startsWith("preset-");
    window.history.replaceState(null, "", isSaved ? `${pathname}?view=${key}` : pathname);
  }

  async function saveView(name: string, shared: boolean) {
    const definition = { ...query, columns: view.columns ?? [], filter: query.filter ?? undefined };
    const view_ = await attempt(() => crm.saveView(object, { name, shared, definition }), `View “${name}” saved.`);
    if (!view_) return;
    setSaving(null);
    viewsState.setData([...(viewsState.data ?? []), view_]);
    open(view_.id, view_.definition);
  }
  async function updateView(patch: { name?: string; shared?: boolean; definition?: ViewDefinition }) {
    if (!saved) return;
    const next = await attempt(() => crm.updateView(saved.id, patch), "View updated.");
    if (!next) return;
    setSaving(null);
    viewsState.setData((viewsState.data ?? []).map((v) => (v.id === next.id ? next : v)));
    if (patch.definition) setView(next.definition);
  }
  async function bulk(action: string, values: JsonObject = {}) {
    const result = await attempt(() => crm.bulk(object, action, selected, values));
    if (!result) return false;
    const verb = { update: "updated", archive: "archived", restore: "restored", delete: "deleted" }[action];
    if (result.done.length) notify(`${result.done.length} ${verb}.`);
    if (result.errors.length) notify(`${result.errors.length} failed: ${result.errors[0].message}`, "error");
    setSelected([]);
    state.reload();
    return true;
  }
  const toggleSort = (field: CrmField) => {
    const current = view.sort?.[0];
    change({ sort: current?.field !== field.key ? [{ field: field.key }] : current.descending ? [] : [{ field: field.key, descending: true }] });
  };

  if (fieldsError) return <EmptyState icon="alert" title={`${plural} could not be opened`} description={fieldsError} />;
  const sortable = (fields ?? []).filter((f) => !f.filterOnly);
  const groupable = sortable.filter((f) => ["select", "relation", "boolean"].includes(f.kind));
  const group = sortable.find((f) => f.key === view.groupBy);
  const rules = countRules(query.filter);
  const starred = favorites.some((f) => f.href === pathname);

  return (
    <>
      <PageHeader
        title={plural}
        description={description ?? info?.description}
        actions={
          <>
            <IconButton icon="star" label={starred ? "Remove from favourites" : "Add to favourites"} aria-pressed={starred} className={starred ? "starred" : undefined}
              onClick={() => toggleFavorite({ href: pathname, label: plural })} />
            {config.can.update ? <Button size="sm" disabled={!fields} onClick={() => setImporting(true)}><Icon name="upload" size={15} /> Import</Button> : null}
            <Button size="sm" disabled={exporting} onClick={() => {
              setExporting(true);
              void attempt(() => crm.exportCsv(object, { ...query, groupBy: undefined, columns: view.columns?.length ? query.columns : [] })).finally(() => setExporting(false));
            }}>
              {exporting ? <Spinner /> : <Icon name="download" size={15} />} Export
            </Button>
            {config.can.update ? (
              <Button size="sm" variant="primary" onClick={() => setCreating(true)}><Icon name="plus" size={15} /> New {singular.toLowerCase()}</Button>
            ) : null}
          </>
        }
      />

      <div className="view-tabs" role="tablist" aria-label="Views">
        {viewKey === "linked" ? <button type="button" role="tab" aria-selected className="view-tab active">Selection</button> : null}
        {builtIn.map((p) => (
          <button key={p.key} type="button" role="tab" aria-selected={viewKey === p.key} className={`view-tab${viewKey === p.key ? " active" : ""}`} onClick={() => open(p.key, p.definition)}>{p.name}</button>
        ))}
        {viewsState.data?.map((v) => (
          <button key={v.id} type="button" role="tab" aria-selected={viewKey === v.id} className={`view-tab${viewKey === v.id ? " active" : ""}`} title={v.shared ? "Shared with the workspace" : "Only you see this view"} onClick={() => open(v.id, v.definition)}>
            {v.shared ? <Icon name="users" size={13} /> : null} {v.name}
          </button>
        ))}
      </div>

      <div className="card">
        <div className="list-toolbar">
          <div className="searchbox small">
            <input type="search" aria-label={`Search ${plural.toLowerCase()}`} placeholder={`Search ${plural.toLowerCase()}`} value={search} onChange={(e) => setSearch(e.target.value)} />
          </div>
          <Button size="sm" aria-expanded={panel === "filter"} onClick={() => setPanel(panel === "filter" ? null : "filter")}>
            <Icon name="filter" size={15} /> Filter{rules ? ` (${rules})` : ""}
          </Button>
          <Button size="sm" aria-expanded={panel === "columns"} onClick={() => setPanel(panel === "columns" ? null : "columns")}>
            <Icon name="columns" size={15} /> Columns
          </Button>
          <div className="compact-select"><FieldSelect label="Sort by" empty="Newest first" fields={sortable} value={view.sort?.[0]?.field ?? ""}
            onChange={(field) => change({ sort: field ? [{ field }] : [] })} /></div>
          <div className="compact-select"><FieldSelect label="Group by" empty="No grouping" fields={groupable} value={view.groupBy ?? ""} onChange={(groupBy) => change({ groupBy: groupBy || undefined })} /></div>
          <label className="check-label"><input type="checkbox" checked={view.archived ?? false} onChange={(e) => change({ archived: e.target.checked })} /> Archived</label>
          <span className="spacer" />
          {dirty ? (
            <>
              <Button size="sm" variant="ghost" onClick={() => open(viewKey === "linked" ? "all" : viewKey, viewKey === "linked" ? {} : base)}>Reset</Button>
              {saved && (saved.shared ? config.can.shareViews : saved.mine) ? <Button size="sm" onClick={() => void updateView({ definition: { ...query, columns: view.columns ?? [] } })}>Save changes</Button> : null}
              <Button size="sm" onClick={() => setSaving("new")}>Save as view</Button>
            </>
          ) : saved && (saved.shared ? config.can.shareViews : saved.mine) ? (
            <>
              <Button size="sm" variant="ghost" onClick={() => setSaving("rename")}>Edit view</Button>
              <Button size="sm" variant="ghost" onClick={() => void attempt(() => crm.deleteView(saved.id), "View deleted.").then((done) => {
                if (!done) return;
                viewsState.setData((viewsState.data ?? []).filter((v) => v.id !== saved.id));
                open("all", {});
              })}>Delete view</Button>
            </>
          ) : null}
        </div>

        {panel === "filter" && fields ? (
          <div className="list-panel stack"><AssistFilter object={object} onFilter={(filter) => change({ filter })} /><FilterBuilder filter={asGroup(view.filter)} fields={fields} onChange={(filter: Group) => change({ filter })} /></div>
        ) : null}
        {panel === "columns" && fields ? <ColumnEditor fields={sortable} columns={columns} onChange={(next) => change({ columns: next })} /> : null}

        {selected.length ? <BulkBar count={selected.length} fields={fields ?? []} archived={view.archived ?? false} onAction={bulk} onClear={() => setSelected([])} /> : null}
        {error ? <div className="list-panel"><Alert tone="error">{error} <button type="button" className="text-link" onClick={state.reload}>Try again</button></Alert></div> : null}

        {!data && loading ? (
          <div className="skeleton-rows" aria-label="Loading">{Array.from({ length: 8 }, (_, i) => <div key={i} className="skeleton" />)}</div>
        ) : data && !records.length ? (
          <EmptyState
            icon={info?.icon ?? "database"}
            title={rules || view.search || view.archived ? "Nothing matches" : `No ${plural.toLowerCase()} yet`}
            description={rules || view.search ? "Change the search or filter to see more." : view.archived ? "Archived records show up here." : `Create the first one or import a CSV file.`}
            action={!rules && !view.search && !view.archived && config.can.update ? <Button variant="primary" onClick={() => setCreating(true)}>New {singular.toLowerCase()}</Button> : undefined}
          />
        ) : data ? (
          <div className={`table-wrap${loading ? " refreshing" : ""}`}>
            <table className="table records">
              <thead>
                <tr>
                  <th className="select-cell"><input type="checkbox" aria-label="Select all on this page" checked={selected.length === records.length} onChange={(e) => setSelected(e.target.checked ? records.map((r) => r.id) : [])} /></th>
                  <th className="sticky-cell">Name</th>
                  {columns.map((column) => {
                    const sort = view.sort?.[0]?.field === column.key ? view.sort[0] : null;
                    return (
                      <th key={column.key} aria-sort={sort ? (sort.descending ? "descending" : "ascending") : undefined}>
                        <button type="button" className="th-button" onClick={() => toggleSort(column)}>
                          {column.group ? `${column.group}: ` : ""}{column.label}{sort ? (sort.descending ? " ↓" : " ↑") : ""}
                        </button>
                      </th>
                    );
                  })}
                  <th aria-label="Actions" />
                </tr>
              </thead>
              <tbody>
                {records.map((record, i) => {
                  const key = group ? JSON.stringify(record[group.key] ?? null) : "";
                  const header = group && (i === 0 || key !== JSON.stringify(records[i - 1][group.key] ?? null));
                  const count = data.groups.find((g) => JSON.stringify(g.value ?? null) === key)?.count;
                  return [
                    header ? (
                      <tr key={`g${key}`} className="group-row"><td colSpan={columns.length + 3}>{displayValue(group, record[group.key], labels) || "None"} <span className="badge">{count}</span></td></tr>
                    ) : null,
                    <tr key={record.id} className={selected.includes(record.id) ? "selected" : undefined}>
                      <td className="select-cell"><input type="checkbox" aria-label={`Select ${record.title}`} checked={selected.includes(record.id)}
                        onChange={(e) => setSelected((ids) => (e.target.checked ? [...ids, record.id] : ids.filter((id) => id !== record.id)))} /></td>
                      <td className="sticky-cell"><Link className="cell-title" href={recordHref(object, record.id)}>{record.title}</Link></td>
                      {columns.map((column) => (
                        <InlineCell key={column.key} object={object} field={column} record={record} labels={labels}
                          editable={config.can.update && column.editable && !view.archived}
                          onSaved={() => { state.reload(); }} />
                      ))}
                      <td className="row-end"><IconButton icon="panel" label={`Preview ${record.title}`} onClick={() => setPreview(record)} /></td>
                    </tr>,
                  ];
                })}
              </tbody>
            </table>
          </div>
        ) : null}

        {data && data.total > 0 ? (
          <div className="pagination">
            <span className="page-meta">{offset + 1}–{offset + records.length} of {data.total.toLocaleString()}</span>
            <div className="inline-actions">
              <Button size="sm" disabled={offset === 0 || loading} onClick={() => setOffset(Math.max(0, offset - PAGE))}>Previous</Button>
              <Button size="sm" disabled={offset + PAGE >= data.total || loading} onClick={() => setOffset(offset + PAGE)}>Next</Button>
            </div>
          </div>
        ) : null}
      </div>

      {preview ? <RecordSummary object={object} id={preview.id} title={preview.title} onClose={() => setPreview(null)} /> : null}
      <RecordDialog object={object} label={singular} open={creating} onClose={() => setCreating(false)} />
      {importing ? <ImportDialog object={object} plural={plural} fields={fields ?? []} onClose={() => setImporting(false)} onDone={changed} /> : null}
      {saving ? <ViewDialog view={saving === "rename" ? saved : undefined} maySave={config.can.shareViews} onClose={() => setSaving(null)}
        onSave={(name, shared) => (saving === "rename" ? updateView({ name, shared }) : saveView(name, shared))} /> : null}
    </>
  );
}

function InlineCell({ object, field, record, labels, editable, onSaved }: {
  object: string; field: CrmField; record: Row; labels: Record<string, Record<string, string>>; editable: boolean; onSaved: () => void;
}) {
  const [draft, setDraft] = useState<{ value: JsonValue } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const value = record[field.key];
  if (!draft) {
    return (
      <td className={editable ? "editable" : undefined} onDoubleClick={() => editable && setDraft({ value: (value ?? null) as JsonValue })}>
        <FieldValue field={field} value={value} labels={labels} />
        {editable ? <button type="button" className="cell-edit" aria-label={`Edit ${field.label} of ${record.title}`} onClick={() => setDraft({ value: (value ?? null) as JsonValue })}><Icon name="edit" size={13} /></button> : null}
      </td>
    );
  }
  async function save() {
    setBusy(true);
    setError(null);
    try {
      await crm.update(object, record.id, { [field.key]: draft?.value ?? null });
      setDraft(null);
      onSaved();
    } catch (cause) {
      setError(formatApiError(cause));
    } finally {
      setBusy(false);
    }
  }
  return (
    <td className="editing">
      <form onSubmit={(e) => { e.preventDefault(); void save(); }} onKeyDown={(e) => e.key === "Escape" && setDraft(null)} aria-label={`Edit ${field.label}`}>
        <FieldInput field={field} value={draft.value} autoFocus label={labels[field.relation ?? ""]?.[String(value)]} onChange={(next) => setDraft({ value: next })} />
        <Button size="sm" variant="primary" type="submit" disabled={busy}>Save</Button>
        <IconButton type="button" icon="close" label="Cancel" onClick={() => setDraft(null)} />
      </form>
      {error ? <div className="cell-error" role="alert">{error}</div> : null}
    </td>
  );
}

function ColumnEditor({ fields, columns, onChange }: { fields: CrmField[]; columns: CrmField[]; onChange: (keys: string[]) => void }) {
  const keys = columns.map((c) => c.key);
  const move = (i: number, by: number) => {
    const next = [...keys];
    [next[i], next[i + by]] = [next[i + by], next[i]];
    onChange(next);
  };
  return (
    <div className="list-panel">
      <ol className="column-list">
        {columns.map((column, i) => (
          <li key={column.key}>
            <span>{column.group ? `${column.group}: ` : ""}{column.label}</span>
            <IconButton icon="chevron-left" label={`Move ${column.label} left`} disabled={i === 0} onClick={() => move(i, -1)} />
            <IconButton icon="chevron-right" label={`Move ${column.label} right`} disabled={i === columns.length - 1} onClick={() => move(i, 1)} />
            <IconButton icon="close" label={`Remove ${column.label}`} disabled={columns.length === 1} onClick={() => onChange(keys.filter((k) => k !== column.key))} />
          </li>
        ))}
      </ol>
      <div className="compact-select"><FieldSelect label="Add column" empty="Add a column…" value="" fields={fields.filter((f) => !keys.includes(f.key))} onChange={(key) => key && onChange([...keys, key])} /></div>
    </div>
  );
}

function BulkBar({ count, fields, archived, onAction, onClear }: {
  count: number; fields: CrmField[]; archived: boolean; onAction: (action: string, values?: JsonObject) => Promise<boolean>; onClear: () => void;
}) {
  const { config } = useCrm();
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [key, setKey] = useState("");
  const [value, setValue] = useState<JsonValue>(null);
  const [busy, setBusy] = useState(false);
  const editable = fields.filter((f) => f.editable && !f.group);
  const field = editable.find((f) => f.key === key);
  const run = async (action: string, values?: JsonObject) => {
    setBusy(true);
    await onAction(action, values);
    setBusy(false);
    setEditing(false);
    setDeleting(false);
  };
  return (
    <div className="bulk-bar" role="region" aria-label="Selected records">
      <strong>{count} selected</strong>
      {config.can.update && !archived ? <Button size="sm" onClick={() => setEditing(true)}>Edit a field</Button> : null}
      {config.can.archive && !archived ? <Button size="sm" disabled={busy} onClick={() => void run("archive")}>Archive</Button> : null}
      {config.can.update && archived ? <Button size="sm" disabled={busy} onClick={() => void run("restore")}>Restore</Button> : null}
      {config.can.destroy && archived ? <Button size="sm" variant="danger-soft" onClick={() => setDeleting(true)}>Delete permanently</Button> : null}
      <Button size="sm" variant="ghost" onClick={onClear}>Clear selection</Button>
      <Modal open={editing} onClose={() => setEditing(false)} title={`Edit ${count} record${count === 1 ? "" : "s"}`}
        footer={<><Button onClick={() => setEditing(false)}>Cancel</Button><Button variant="primary" disabled={!field || busy} onClick={() => void run("update", { [key]: value })}>Update {count}</Button></>}>
        <div className="stack">
          <FieldSelect label="Field to change" empty="Choose a field…" fields={editable} value={key} onChange={(next) => { setKey(next); setValue(null); }} />
          {field ? <FieldInput key={key} field={field} value={value} onChange={setValue} /> : null}
          {field && (value === null || value === "") ? <p className="muted small">Leaving this empty clears the field.</p> : null}
        </div>
      </Modal>
      <Modal open={deleting} onClose={() => setDeleting(false)} title={`Delete ${count} record${count === 1 ? "" : "s"} permanently?`}
        footer={<><Button onClick={() => setDeleting(false)}>Cancel</Button><Button variant="danger" disabled={busy} onClick={() => void run("delete")}>Delete permanently</Button></>}>
        <p>They and their timeline cannot be brought back.</p>
      </Modal>
    </div>
  );
}

function ViewDialog({ view, maySave, onClose, onSave }: { view?: SavedView; maySave: boolean; onClose: () => void; onSave: (name: string, shared: boolean) => Promise<void> }) {
  const [name, setName] = useState(view?.name ?? "");
  const [shared, setShared] = useState(view?.shared ?? false);
  return (
    <Modal open onClose={onClose} title={view ? "Edit view" : "Save view"}>
      <form className="stack" onSubmit={(e) => { e.preventDefault(); void onSave(name.trim(), shared); }}>
        <div className="field"><label className="label" htmlFor="view-name">Name</label><input id="view-name" className="input" autoFocus value={name} onChange={(e) => setName(e.target.value)} /></div>
        <label className="check-label"><input type="checkbox" checked={shared} disabled={!maySave} onChange={(e) => setShared(e.target.checked)} /> Share with the whole workspace</label>
        {!maySave ? <p className="muted small">Your role does not include shared views.</p> : null}
        <div className="form-actions"><Button type="button" onClick={onClose}>Cancel</Button><Button type="submit" variant="primary" disabled={!name.trim()}>Save</Button></div>
      </form>
    </Modal>
  );
}
