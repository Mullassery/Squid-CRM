"use client";

import { isGroup, type CrmField, type Filter, type Group, type Rule } from "@/lib/crm";
import type { JsonValue } from "@/lib/types";
import { FieldInput } from "./fields";
import { Button, IconButton } from "./ui";
import { Icon } from "./icons";

const LABELS: Record<string, string> = {
  eq: "is", neq: "is not", contains: "contains", notContains: "does not contain", startsWith: "starts with",
  isEmpty: "is empty", isNotEmpty: "is not empty", gt: "is more than", gte: "is at least", lt: "is less than", lte: "is at most",
  on: "is on", before: "is before", after: "is after", inLastDays: "in the last … days",
  notInLastDays: "not in the last … days", inNextDays: "in the next … days", period: "is in",
  in: "is any of", notIn: "is none of",
};
const EMPTY = ["isEmpty", "isNotEmpty"];
const OPERATORS: Record<CrmField["kind"], string[]> = {
  text: ["contains", "notContains", "eq", "neq", "startsWith", ...EMPTY],
  select: ["in", "notIn", ...EMPTY],
  relation: ["eq", "neq", ...EMPTY],
  boolean: ["eq"],
  number: ["eq", "gt", "gte", "lt", "lte", ...EMPTY],
  money: ["eq", "gt", "gte", "lt", "lte", ...EMPTY],
  date: ["period", "inLastDays", "notInLastDays", "inNextDays", "on", "before", "after", ...EMPTY],
};
const PERIODS: [string, string][] = [
  ["today", "today"], ["yesterday", "yesterday"], ["tomorrow", "tomorrow"],
  ["thisWeek", "this week"], ["lastWeek", "last week"], ["nextWeek", "next week"],
  ["thisMonth", "this month"], ["lastMonth", "last month"], ["nextMonth", "next month"],
  ["thisQuarter", "this quarter"], ["lastQuarter", "last quarter"], ["nextQuarter", "next quarter"],
  ["thisYear", "this year"], ["lastYear", "last year"], ["nextYear", "next year"],
];

const initialValue = (kind: CrmField["kind"], operator: string): JsonValue | undefined => {
  if (EMPTY.includes(operator)) return undefined;
  if (operator === "period") return "thisMonth";
  if (/Days$/.test(operator)) return 30;
  if (kind === "boolean") return true;
  if (kind === "select") return [];
  return "";
};

function newRule(fields: CrmField[]): Rule {
  const field = fields[0];
  const operator = OPERATORS[field.kind][0];
  return { field: field.key, operator, value: initialValue(field.kind, operator) };
}

/** Rules somebody has started but not finished are left out of the query. */
export function finished(filter: Filter | null | undefined): Filter | undefined {
  if (!filter) return undefined;
  if (!isGroup(filter)) {
    if (EMPTY.includes(filter.operator)) return filter;
    const { value } = filter;
    return value === undefined || value === null || value === "" || (Array.isArray(value) && !value.length) ? undefined : filter;
  }
  const conditions = filter.conditions.map(finished).filter((c): c is Filter => Boolean(c));
  return conditions.length ? { op: filter.op, conditions } : undefined;
}

/** Views may hold a single rule; the editor works on groups. */
export const asGroup = (filter: Filter | null | undefined): Group =>
  !filter ? { op: "and", conditions: [] } : isGroup(filter) ? filter : { op: "and", conditions: [filter] };

export function FieldSelect({ fields, value, onChange, label, empty }: {
  fields: CrmField[]; value: string; onChange: (key: string) => void; label: string; empty?: string;
}) {
  const groups = [...new Set(fields.map((f) => f.group ?? ""))];
  return (
    <select className="select" aria-label={label} value={value} onChange={(e) => onChange(e.target.value)}>
      {empty !== undefined ? <option value="">{empty}</option> : null}
      {groups.map((group) =>
        group ? (
          <optgroup key={group} label={group}>
            {fields.filter((f) => f.group === group).map((f) => <option key={f.key} value={f.key}>{f.label}</option>)}
          </optgroup>
        ) : (
          fields.filter((f) => !f.group).map((f) => <option key={f.key} value={f.key}>{f.label}</option>)
        ),
      )}
    </select>
  );
}

function RuleRow({ rule, fields, onChange, onRemove }: {
  rule: Rule; fields: CrmField[]; onChange: (rule: Rule) => void; onRemove: () => void;
}) {
  const field = fields.find((f) => f.key === rule.field);
  if (!field) {
    return (
      <div className="filter-rule">
        <span className="alert warning">The field {rule.field} no longer exists.</span>
        <IconButton icon="close" label="Remove condition" onClick={onRemove} />
      </div>
    );
  }
  const operators = OPERATORS[field.kind].includes(rule.operator) ? OPERATORS[field.kind] : [rule.operator, ...OPERATORS[field.kind]];
  const many = Array.isArray(rule.value) ? rule.value.map(String) : rule.value ? [String(rule.value)] : [];
  return (
    <div className="filter-rule">
      <FieldSelect label="Field" fields={fields} value={rule.field} onChange={(key) => {
        const next = fields.find((f) => f.key === key) ?? field;
        const operator = OPERATORS[next.kind][0];
        onChange({ field: key, operator, value: initialValue(next.kind, operator) });
      }} />
      <select className="select" aria-label="Condition" value={rule.operator} onChange={(e) => {
        const operator = e.target.value;
        const keep = field.kind !== "date" && !EMPTY.includes(operator) && !EMPTY.includes(rule.operator);
        onChange({ ...rule, operator, value: keep ? rule.value : initialValue(field.kind, operator) });
      }}>
        {operators.map((o) => <option key={o} value={o}>{LABELS[o] ?? o}</option>)}
      </select>
      {EMPTY.includes(rule.operator) ? null : rule.operator === "period" ? (
        <select className="select" aria-label="Period" value={String(rule.value)} onChange={(e) => onChange({ ...rule, value: e.target.value })}>
          {PERIODS.map(([value, label]) => <option key={value} value={value}>{label}</option>)}
        </select>
      ) : /Days$/.test(rule.operator) ? (
        <input className="input" type="number" min="0" aria-label="Days" value={String(rule.value ?? "")}
          onChange={(e) => onChange({ ...rule, value: e.target.value === "" ? null : Number(e.target.value) })} />
      ) : field.kind === "select" ? (
        <div className="chip-row" role="group" aria-label={`${field.label} values`}>
          {field.options?.map((o) => {
            const on = many.includes(o.value);
            return (
              <button key={o.value} type="button" aria-pressed={on} className={`chip${on ? " active" : ""}`}
                onClick={() => onChange({ ...rule, value: on ? many.filter((v) => v !== o.value) : [...many, o.value] })}>
                {o.label}
              </button>
            );
          })}
        </div>
      ) : field.kind === "relation" && field.relation === "member" && rule.value === "me" ? (
        <Button size="sm" type="button" onClick={() => onChange({ ...rule, value: "" })}>Me <Icon name="close" size={12} /></Button>
      ) : field.kind === "money" ? (
        <input className="input" type="number" step="any" aria-label="Amount" value={String(rule.value ?? "")}
          onChange={(e) => onChange({ ...rule, value: e.target.value === "" ? null : Number(e.target.value) })} />
      ) : (
        <div className="filter-value">
          <FieldInput field={field.kind === "date" ? { ...field, key: "date" } : field} value={rule.value} onChange={(value) => onChange({ ...rule, value })} />
          {field.relation === "member" ? <Button size="sm" variant="ghost" type="button" onClick={() => onChange({ ...rule, value: "me" })}>Me</Button> : null}
        </div>
      )}
      <IconButton type="button" icon="close" label="Remove condition" onClick={onRemove} />
    </div>
  );
}

export function FilterBuilder({ filter, fields, onChange, depth = 0 }: {
  filter: Group; fields: CrmField[]; onChange: (filter: Group) => void; depth?: number;
}) {
  const replace = (index: number, next?: Filter) =>
    onChange({ ...filter, conditions: next ? filter.conditions.map((c, i) => (i === index ? next : c)) : filter.conditions.filter((_, i) => i !== index) });
  return (
    <div className={`filter-group${depth ? " nested" : ""}`}>
      {filter.conditions.length > 1 || depth ? (
        <div className="filter-op">
          Match
          <select className="select" aria-label="Match all or any" value={filter.op} onChange={(e) => onChange({ ...filter, op: e.target.value as Group["op"] })}>
            <option value="and">all</option>
            <option value="or">any</option>
          </select>
          of these
        </div>
      ) : null}
      {filter.conditions.map((condition, i) =>
        isGroup(condition) ? (
          <div key={i} className="filter-nested">
            <FilterBuilder filter={condition} fields={fields} depth={depth + 1} onChange={(next) => replace(i, next)} />
            <IconButton type="button" icon="close" label="Remove group" onClick={() => replace(i)} />
          </div>
        ) : (
          <RuleRow key={i} rule={condition} fields={fields} onChange={(next) => replace(i, next)} onRemove={() => replace(i)} />
        ),
      )}
      <div className="inline-actions">
        <Button type="button" size="sm" variant="ghost" onClick={() => onChange({ ...filter, conditions: [...filter.conditions, newRule(fields)] })}>
          <Icon name="plus" size={14} /> Add condition
        </Button>
        {depth < 3 ? (
          <Button type="button" size="sm" variant="ghost" onClick={() => onChange({ ...filter, conditions: [...filter.conditions, { op: filter.op === "and" ? "or" : "and", conditions: [newRule(fields)] }] })}>
            <Icon name="plus" size={14} /> Add group
          </Button>
        ) : null}
      </div>
    </div>
  );
}
