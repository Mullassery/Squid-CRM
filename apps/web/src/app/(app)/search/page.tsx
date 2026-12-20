"use client";

import { Suspense, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { gql, queries } from "@/lib/graphql";
import { crm, recordHref } from "@/lib/crm";
import { useCrm } from "@/hooks/useCrm";
import { useAsyncData } from "@/hooks/useAsyncData";
import type { SearchResult } from "@/lib/types";
import { Badge, Button, EmptyState, LoadingBlock, PageHeader } from "@/components/ui";
import { Icon } from "@/components/icons";

const filters = [
  { label: "All", value: "" },
  { label: "Leads", value: "lead" },
  { label: "People", value: "person" },
  { label: "Companies", value: "company" },
  { label: "Opportunities", value: "opportunity" },
  { label: "Tasks", value: "task" },
  { label: "Notes", value: "note" },
];

function SearchPageInner() {
  const { config } = useCrm();
  const params = useSearchParams();
  const router = useRouter();
  const initial = params.get("q") ?? "";
  const [query, setQuery] = useState(initial);
  const [type, setType] = useState("");

  const { data, loading, error } = useAsyncData(
    async () => {
      if (!initial.trim()) return null;
      const [found, leads] = await Promise.all([
        gql<{ search: SearchResult }>(queries.search, { q: initial.trim(), limit: 30 }),
        config.leads ? crm.query("lead", { search: initial.trim(), columns: [], limit: 30 }) : null,
      ]);
      return [
        ...found.search.edges.map(({ node }) => ({ object: node.objectNameSingular, id: node.recordId, label: node.label, kind: node.objectLabelSingular }))
          .filter((hit) => hit.object !== "lead"),
        ...(leads?.records ?? []).map((lead) => ({ object: "lead", id: lead.id, label: lead.title, kind: "Lead" })),
      ];
    },
    [initial, config.leads],
  );

  const results = (data ?? []).filter((record) => !type || record.object === type);

  return (
    <>
      <PageHeader
        title="Search"
        description="Leads, people, companies, opportunities, tasks, notes and custom objects."
      />

      <form
        className="card"
        style={{ padding: 14, marginBottom: 18, display: "flex", gap: 10 }}
        onSubmit={(event) => {
          event.preventDefault();
          const next = query.trim();
          router.push(next ? `/search?q=${encodeURIComponent(next)}` : "/search");
        }}
      >
        <input
          className="input"
          autoFocus
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search by name, email, domain, title…"
        />
        <Button variant="primary" type="submit">
          <Icon name="search" size={15} />
          Search
        </Button>
      </form>

      <div className="tabs" style={{ marginBottom: 16 }}>
        {filters.filter((f) => f.value !== "lead" || config.leads).map((filter) => (
          <button
            key={filter.value}
            type="button"
            className={`tab${type === filter.value ? " active" : ""}`}
            onClick={() => setType(filter.value)}
          >
            {filter.label}
          </button>
        ))}
      </div>

      {!initial.trim() ? (
        <EmptyState
          icon="search"
          title="Search your workspace"
          description="Try an email, company domain or record title."
        />
      ) : loading ? (
        <LoadingBlock label="Searching…" />
      ) : error ? (
        <EmptyState icon="search" title="Search failed" description={error} />
      ) : results.length === 0 ? (
        <EmptyState
          icon="search"
          title={`No matches for “${initial}”`}
          description="Try a shorter query or a different object filter."
        />
      ) : (
        <div className="card">
          <div className="card-header">
            <h2>{results.length} result{results.length === 1 ? "" : "s"}</h2>
          </div>
          <div className="table-wrap">
            <table className="table">
              <tbody>
                {results.map((record) => {
                  const href = recordHref(record.object, record.id);
                  return (
                    <tr key={`${record.object}-${record.id}`}>
                      <td style={{ width: 34 }}>
                        <span className="avatar sm">{record.label.slice(0, 1).toUpperCase()}</span>
                      </td>
                      <td>
                        <Link className="cell-title" href={href}>
                          {record.label}
                        </Link>
                      </td>
                      <td style={{ textAlign: "right" }}>
                        <div className="inline-actions" style={{ justifyContent: "flex-end" }}>
                          <Badge>{record.kind}</Badge>
                          <Link className="icon-btn" href={href} aria-label="Open record">
                            <Icon name="chevron-right" size={16} />
                          </Link>
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      )}
    </>
  );
}

export default function SearchPage() {
  return (
    <Suspense fallback={<LoadingBlock label="Loading search…" />}>
      <SearchPageInner />
    </Suspense>
  );
}
