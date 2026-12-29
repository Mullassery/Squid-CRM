import { api, apiUrl, ApiError } from "./api";
import type { JsonObject, JsonValue } from "./types";

/* Types and calls for /rest/crm. The field catalogue served by the API decides
   what lists, filters and forms offer, so custom fields need no code here. */

export type FieldKind = "text" | "number" | "money" | "date" | "select" | "relation" | "boolean";

export interface CrmField {
  key: string;
  label: string;
  kind: FieldKind;
  options?: { value: string; label: string }[];
  relation?: string;
  custom: boolean;
  group?: string;
  editable: boolean;
  filterOnly: boolean;
}

export interface Money {
  amountMicros: number | null;
  currencyCode: string | null;
}

export interface Total {
  currencyCode: string | null;
  amountMicros: number;
  weightedMicros: number;
  count?: number;
}

export type Row = { id: string; title: string } & Record<string, unknown>;
export type Labels = Record<string, Record<string, string>>;

export interface Rule {
  field: string;
  operator: string;
  value?: JsonValue;
}
export interface Group {
  op: "and" | "or";
  conditions: Filter[];
}
export type Filter = Rule | Group;

export interface ViewDefinition {
  filter?: Filter | null;
  sort?: { field: string; descending?: boolean }[];
  groupBy?: string | null;
  columns?: string[];
  search?: string | null;
  archived?: boolean;
}

export interface QueryResult {
  records: Row[];
  total: number;
  groups: { value: JsonValue; count: number }[];
  labels: Labels;
}

export interface SavedView {
  id: string;
  name: string;
  definition: ViewDefinition;
  shared: boolean;
  mine: boolean;
}

export interface CrmRecord {
  id: string;
  object: string;
  title: string;
  archivedAt: string | null;
  fields: Record<string, unknown>;
  labels: Labels;
}

export interface RecordRef {
  object: string;
  id: string;
  title?: string;
}

export interface TimelineItem {
  id: string;
  kind: string;
  title: string | null;
  body: string | null;
  source: string;
  occurredAt: string;
  endsAt?: string | null;
  actor: { type?: string; name?: string } | null;
  properties: Record<string, unknown>;
  targets: RecordRef[];
}

export interface Association extends RecordRef {
  title: string;
  label: string;
  kind: "PRIMARY" | "LINK";
  detail?: string | null;
  amount?: Money | null;
  associationId?: string;
}

export interface Stage {
  id: string;
  name: string;
  kind: "OPEN" | "WON" | "LOST";
  probability: number;
  position: number;
  requiredFields: string[];
}
export interface Pipeline {
  id: string;
  name: string;
  isDefault: boolean;
  stages: Stage[];
}
export interface BoardCard {
  id: string;
  title: string;
  amount: Money | null;
  closeDate: string | null;
  ownerName: string | null;
  companyName: string | null;
  stageEnteredAt: string | null;
  overdueTasks: number;
}
export interface BoardStage extends Omit<Stage, "position"> {
  count: number;
  totals: Total[];
  cards: BoardCard[];
}

export interface CrmConfig {
  leads: boolean;
  memberId: string | null;
  /** Set if the server has a language model to ask. */
  assist?: { model: string; host: string | null } | null;
  can: Record<"read" | "update" | "archive" | "destroy" | "shareViews" | "configure" | "automate" | "connect", boolean>;
}

export type RuleTrigger =
  | { type: "created" }
  | { type: "updated"; fields?: string[] }
  | { type: "stageChanged"; stageId?: string | null }
  | { type: "activityLogged"; kinds?: string[] }
  | { type: "responseOverdue" }
  | { type: "schedule"; every: "hour" | "day"; at?: string | null; timeZone?: string | null; repeatAfterDays?: number | null };
export type RuleAction =
  | { type: "assign"; members: string[]; strategy: "roundRobin" | "leastLoaded"; reassign?: boolean; respondWithinMinutes?: number | null }
  | { type: "updateFields"; values: JsonObject }
  | { type: "createTask"; title: string; body?: string | null; dueInDays?: number | null; priority?: string | null; assigneeId?: string | null }
  | { type: "moveStage"; stageId: string }
  | { type: "sendWebhook"; webhookId: string };
export interface Automation {
  id: string;
  name: string;
  object: string;
  trigger: RuleTrigger;
  filter: Filter | null;
  actions: RuleAction[];
  enabled: boolean;
  stopAfter: boolean;
  succeeded: number;
  failed: number;
  lastRunAt: string | null;
}
export interface AutomationRun {
  id: string;
  object: string;
  recordId: string;
  recordTitle: string | null;
  state: string;
  lastError: string | null;
  createdAt: string;
}
export interface ScoreRule {
  name: string;
  points: number;
  filter: Filter;
}
export interface LeadForm {
  id?: string;
  name: string;
  title: string;
  intro: string | null;
  fields: { key: string; label: string; required?: boolean }[];
  consentText: string | null;
  consentRequired: boolean;
  consentPurposes: string[];
  privacyUrl: string | null;
  successMessage: string;
  leadSource: string | null;
  enabled: boolean;
  submissions?: number;
  lastSubmissionAt?: string | null;
  createdAt?: string;
  updatedAt?: string;
}
export interface FormConsent {
  at: string;
  formId: string;
  formName: string | null;
  given: boolean;
  text: string | null;
  purposes: string[];
}
export interface Channel {
  id: string;
  name: string;
  kind: "CALL" | "MESSAGE";
  mapping: Record<string, string>;
  createLeads: boolean;
  enabled: boolean;
  received: number;
  unmatched: number;
  lastEventAt: string | null;
  lastError: string | null;
}
export interface ChannelPreset {
  name: string;
  kind: Channel["kind"];
  mapping: Record<string, string>;
  recordingUrl?: string;
}

export interface MissingField {
  key: string;
  label: string;
}

/** Fields a stage still needs, if that is why a move was refused. */
export function missingFields(error: unknown): MissingField[] | null {
  if (!(error instanceof ApiError) || error.code !== "MISSING_FIELDS") return null;
  return (error.details as { missingFields?: MissingField[] }).missingFields ?? null;
}

/* Objects ------------------------------------------------------------------ */

export interface ObjectInfo {
  /** Name the API uses. */
  object: string;
  /** Part of the address, e.g. `people`. */
  path: string;
  label: string;
  labelPlural: string;
  icon: "users" | "building" | "target" | "check" | "note" | "spark" | "database";
  description: string;
  columns: string[];
}

export const OBJECTS: ObjectInfo[] = [
  {
    object: "lead", path: "leads", label: "Lead", labelPlural: "Leads", icon: "spark",
    description: "Enquiries that are not yet qualified. Convert one to create the person, company and deal.",
    columns: ["email", "companyName", "status", "leadSource", "score", "ownerId", "lastActivityAt", "createdAt"],
  },
  {
    object: "person", path: "people", label: "Person", labelPlural: "People", icon: "users",
    description: "Contacts and the companies they work for.",
    columns: ["email", "phone", "companyId", "jobTitle", "lifecycleStage", "lastActivityAt"],
  },
  {
    object: "company", path: "companies", label: "Company", labelPlural: "Companies", icon: "building",
    description: "Accounts, their owners, people and deals.",
    columns: ["website", "industry", "accountOwnerId", "peopleCount", "openDealCount", "lastActivityAt"],
  },
  {
    object: "opportunity", path: "opportunities", label: "Opportunity", labelPlural: "Opportunities", icon: "target",
    description: "Deals in every pipeline.",
    columns: ["stageId", "amount", "closeDate", "probability", "companyId", "ownerId"],
  },
  {
    object: "task", path: "tasks", label: "Task", labelPlural: "Tasks", icon: "check",
    description: "Follow-ups and who does them.",
    columns: ["status", "priority", "dueAt", "assigneeId"],
  },
  {
    object: "note", path: "notes", label: "Note", labelPlural: "Notes", icon: "note",
    description: "Meeting notes and anything worth keeping.",
    columns: ["body", "createdBy", "createdAt"],
  },
];

export function objectInfo(name: string): ObjectInfo | undefined {
  return OBJECTS.find((o) => o.object === name || o.path === name);
}

export function recordHref(object: string, id: string): string {
  const info = objectInfo(object);
  return info ? `/objects/${info.path}/${id}` : `/custom/${encodeURIComponent(object)}/${id}`;
}

export function listHref(object: string, filter?: Filter): string {
  const info = objectInfo(object);
  const base = info ? `/objects/${info.path}` : `/custom/${encodeURIComponent(object)}`;
  return filter ? `${base}?filter=${encodeURIComponent(JSON.stringify(filter))}` : base;
}

/* Calls -------------------------------------------------------------------- */

const timeZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;
const json = (value: unknown) => value as JsonObject;

export const crm = {
  config: () => api.get<CrmConfig>("/rest/crm/config"),
  fields: async (object: string) =>
    (await api.get<{ fields: CrmField[] }>(`/rest/crm/fields/${object}`)).fields,
  query: (object: string, query: ViewDefinition & { limit?: number; offset?: number }) =>
    api.post<QueryResult>(`/rest/crm/query/${object}`, json({ ...query, timeZone: timeZone() })),
  record: (object: string, id: string) => api.get<CrmRecord>(`/rest/crm/records/${object}/${id}`),
  create: (object: string, values: JsonObject) =>
    api.post<CrmRecord>(`/rest/crm/records/${object}`, values),
  update: (object: string, id: string, values: JsonObject) =>
    api.patch<CrmRecord>(`/rest/crm/records/${object}/${id}`, values),
  archive: (object: string, id: string) => api.delete(`/rest/crm/records/${object}/${id}`),
  destroy: (object: string, id: string) =>
    api.delete(`/rest/crm/records/${object}/${id}`, { permanent: true }),
  restore: (object: string, id: string) => api.post(`/rest/crm/records/${object}/${id}/restore`, {}),
  bulk: (object: string, action: string, ids: string[], values: JsonObject = {}) =>
    api.post<{ done: string[]; errors: { id: string; message: string }[] }>(
      `/rest/crm/bulk/${object}`,
      json({ action, ids, values }),
    ),
  timeline: (path: string, query: Record<string, string | number | boolean | undefined>) =>
    api.get<{ items: TimelineItem[]; nextCursor: string | null }>(path, query),
  createActivity: (input: JsonObject) => api.post<{ id: string }>("/rest/crm/activities", input),
  updateActivity: (id: string, patch: JsonObject) => api.patch(`/rest/crm/activities/${id}`, patch),
  deleteActivity: (id: string) => api.delete(`/rest/crm/activities/${id}`),
  associations: async (object: string, id: string) =>
    (await api.get<{ associations: Association[] }>(`/rest/crm/records/${object}/${id}/associations`)).associations,
  associate: (from: RecordRef, to: RecordRef, label = "") =>
    api.post("/rest/crm/associations", json({
      from: { object: from.object, id: from.id }, to: { object: to.object, id: to.id }, label,
    })),
  dissociate: (id: string) => api.delete(`/rest/crm/associations/${id}`),
  move: (id: string, input: { stageId: string; beforeId?: string; fields?: JsonObject }) =>
    api.post<{ stageChanged: boolean; from: string | null }>(`/rest/crm/opportunities/${id}/move`, json(input)),
  stageHistory: async (id: string) =>
    (await api.get<{ history: { id: string; from: string | null; to: string; secondsInPrevious: number | null; changedAt: string; actor: { name?: string } | null }[] }>(
      `/rest/crm/opportunities/${id}/history`,
    )).history,
  leadMatches: (id: string) =>
    api.get<Record<"people" | "companies", { id: string; title: string; detail: string | null }[]>>(`/rest/crm/leads/${id}/matches`),
  convertLead: (id: string, input: JsonObject) =>
    api.post<{ personId: string; companyId: string | null; opportunityId: string | null }>(`/rest/crm/leads/${id}/convert`, input),
  pipelines: async () => (await api.get<{ pipelines: Pipeline[] }>("/rest/crm/pipelines")).pipelines,
  views: async (object: string) => (await api.get<{ views: SavedView[] }>(`/rest/crm/views/${object}`)).views,
  saveView: (object: string, input: { name: string; shared: boolean; definition: ViewDefinition }) =>
    api.post<SavedView>(`/rest/crm/views/${object}`, json(input)),
  updateView: (id: string, patch: { name?: string; shared?: boolean; definition?: ViewDefinition }) =>
    api.patch<SavedView>(`/rest/crm/saved-views/${id}`, json(patch)),
  deleteView: (id: string) => api.delete(`/rest/crm/saved-views/${id}`),
  preference: async <T>(key: string) => (await api.get<{ value: T | null }>(`/rest/crm/preferences/${key}`)).value,
  setPreference: (key: string, value: unknown) => api.put(`/rest/crm/preferences/${key}`, json({ value })),
  report: <T>(name: string, query: Record<string, string | undefined>) =>
    api.get<T>(`/rest/crm/reports/${name}`, { ...query, timeZone: timeZone() }),
  dashboard: <T>(mine: boolean) => api.get<T>("/rest/crm/dashboard", { mine, timeZone: timeZone() }),
  automations: () => api.get<{ rules: Automation[]; webhooks: { id: string; host: string | null; description: string | null }[] }>("/rest/crm/automations"),
  saveAutomation: (rule: JsonObject, id?: string) =>
    id ? api.put<Automation>(`/rest/crm/automations/${id}`, rule) : api.post<Automation>("/rest/crm/automations", rule),
  deleteAutomation: (id: string) => api.delete(`/rest/crm/automations/${id}`),
  orderAutomations: (ids: string[]) => api.post("/rest/crm/automations/order", { ids }),
  automationRuns: async (ruleId: string) => (await api.get<{ runs: AutomationRun[] }>("/rest/crm/automations/runs", { ruleId })).runs,
  leadScoring: async () => (await api.get<{ rules: ScoreRule[] }>("/rest/crm/lead-scoring")).rules,
  setLeadScoring: (rules: ScoreRule[]) => api.put<{ changed: number }>("/rest/crm/lead-scoring", json({ rules })),
  leadScore: (id: string) => api.get<{ score: number | null; reasons: { name: string; points: number }[] }>(`/rest/crm/leads/${id}/score`),
  forms: () => api.get<{ forms: LeadForm[]; fields: string[]; purposes: string[] }>("/rest/crm/forms"),
  saveForm: (form: JsonObject, id?: string) => (id ? api.put<{ id: string }>(`/rest/crm/forms/${id}`, form) : api.post<{ id: string }>("/rest/crm/forms", form)),
  deleteForm: (id: string) => api.delete(`/rest/crm/forms/${id}`),
  formConsents: async (object: string, id: string) => (await api.get<{ consents: FormConsent[] }>(`/rest/crm/consents/${object}/${id}`)).consents,
  channels: () => api.get<{ channels: Channel[]; fields: string[]; presets: ChannelPreset[] }>("/rest/crm/channels"),
  saveChannel: (channel: JsonObject, id?: string) =>
    id ? api.put<{ channel: Channel; token?: string }>(`/rest/crm/channels/${id}`, channel) : api.post<{ channel: Channel; token?: string }>("/rest/crm/channels", channel),
  rotateChannel: (id: string) => api.post<{ token: string }>(`/rest/crm/channels/${id}/token`, {}),
  deleteChannel: (id: string) => api.delete(`/rest/crm/channels/${id}`),
  summarize: (object: string, id: string) =>
    api.post<{ summary: string; nextStep: string; suggestions: string[] }>(`/rest/crm/assist/record/${object}/${id}`, {}),
  draftFilter: (object: string, text: string) =>
    api.post<{ filter: Filter; total: number; unclear: string }>(`/rest/crm/assist/filter/${object}`, { text }),
  async exportCsv(object: string, query: ViewDefinition) {
    const response = await fetch(apiUrl(`/rest/crm/export/${object}`), {
      method: "POST",
      credentials: "include",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ...query, timeZone: timeZone() }),
    });
    if (!response.ok) {
      const body = (await response.json().catch(() => null)) as { messages?: string[] } | null;
      throw new ApiError(body?.messages?.join(" ") ?? "The export failed.", response.status);
    }
    const url = URL.createObjectURL(await response.blob());
    const link = document.createElement("a");
    link.href = url;
    link.download = `${objectInfo(object)?.path ?? object}.csv`;
    link.click();
    // Some browsers read the file only after the click has been handled.
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  },
};

/** Create a note or task and link it to a record of any object. */
export async function createLinked(object: "note" | "task", values: JsonObject, target?: RecordRef) {
  const record = await crm.create(object, values);
  if (target) await crm.associate(target, { object, id: record.id });
  return record;
}

/* Formatting --------------------------------------------------------------- */

/** A day without a time is stored as midnight UTC; show that day everywhere. */
const isDay = (value: string) => value.length === 10 || /T00:00:00(\.0+)?(Z|\+00(:00)?)$/.test(value);

export function formatWhen(value: unknown, withTime = true): string {
  if (typeof value !== "string" || !value) return "—";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  const day = isDay(value);
  return new Intl.DateTimeFormat(undefined, {
    day: "numeric", month: "short",
    year: date.getFullYear() === new Date().getFullYear() ? undefined : "numeric",
    ...(withTime && !day ? { hour: "2-digit", minute: "2-digit" } : {}),
    ...(day ? { timeZone: "UTC" } : {}),
  }).format(date);
}

export function relativeTime(value: string | null | undefined): string {
  if (!value) return "Never";
  const seconds = (new Date(value).getTime() - Date.now()) / 1000;
  const format = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
  const units: [Intl.RelativeTimeFormatUnit, number][] = [
    ["year", 31_536_000], ["month", 2_592_000], ["week", 604_800], ["day", 86_400], ["hour", 3600], ["minute", 60],
  ];
  for (const [unit, size] of units) {
    if (Math.abs(seconds) >= size) return format.format(Math.round(seconds / size), unit);
  }
  return "just now";
}

export function formatMoney(
  value: { amountMicros: number | null; currencyCode: string | null } | null | undefined,
  compact = false,
): string {
  if (!value || value.amountMicros === null || value.amountMicros === undefined) return "—";
  const amount = value.amountMicros / 1_000_000;
  try {
    return new Intl.NumberFormat(undefined, {
      style: "currency", currency: value.currencyCode || "USD",
      ...(compact && Math.abs(amount) >= 10_000
        ? { notation: "compact", maximumFractionDigits: 1 }
        : { maximumFractionDigits: 2, minimumFractionDigits: amount % 1 ? 2 : 0 }),
    }).format(amount);
  } catch {
    return `${amount.toLocaleString()} ${value.currencyCode ?? ""}`.trim();
  }
}

/** Amounts in different currencies stay apart. */
export function formatTotals(totals: Total[], key: "amountMicros" | "weightedMicros" = "amountMicros"): string {
  if (!totals.length) return "—";
  return totals
    .map((t) => formatMoney({ amountMicros: t[key], currencyCode: t.currencyCode }, true))
    .join(" + ");
}

export function formatDuration(seconds: number | null | undefined): string {
  if (seconds === null || seconds === undefined) return "—";
  if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))} min`;
  if (seconds < 172_800) return `${Math.round(seconds / 3600)} h`;
  return `${Math.round(seconds / 86_400)} days`;
}

/** Text of a field value, for tables and previews. */
export function displayValue(field: CrmField, value: unknown, labels: Labels = {}): string {
  if (value === null || value === undefined || value === "") return "";
  switch (field.kind) {
    case "money": return value && (value as Money).amountMicros !== null ? formatMoney(value as Money) : "";
    case "date": return formatWhen(value, field.key.endsWith("At"));
    case "boolean": return value ? "Yes" : "No";
    case "number": return Number(value).toLocaleString();
    case "select": return field.options?.find((o) => o.value === value)?.label ?? String(value);
    case "relation": return labels[field.relation ?? ""]?.[String(value)] ?? "Unavailable record";
    default: return String(value);
  }
}

export function isGroup(filter: Filter): filter is Group {
  return "conditions" in filter;
}

export function countRules(filter: Filter | null | undefined): number {
  if (!filter) return 0;
  return isGroup(filter) ? filter.conditions.reduce((n, c) => n + countRules(c), 0) : 1;
}

/** Local value of a `datetime-local` input. */
export function localInput(value: unknown): string {
  if (typeof value !== "string" || !value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  return new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16);
}
