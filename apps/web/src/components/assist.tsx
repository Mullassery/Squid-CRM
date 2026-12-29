"use client";

import { useState } from "react";
import { asGroup } from "./filter-builder";
import { crm, type Group, type RecordRef } from "@/lib/crm";
import { formatApiError } from "@/lib/api";
import { useCrm } from "@/hooks/useCrm";
import { Alert, Button, Spinner } from "./ui";
import { Icon } from "./icons";

/** A summary and next step, on request. Nothing is saved or changed. */
export function AssistPanel({ target }: { target: RecordRef }) {
  const { config } = useCrm();
  const [state, setState] = useState<{ busy?: boolean; error?: string; answer?: Awaited<ReturnType<typeof crm.summarize>> }>({});
  if (!config.assist) return null;
  const { answer } = state;
  return (
    <section className="side-section" aria-label="Summary">
      <div className="side-head"><h3>Summary</h3>
        <Button size="sm" disabled={state.busy} onClick={() => {
          setState({ busy: true });
          crm.summarize(target.object, target.id).then((next) => setState({ answer: next }), (cause) => setState({ error: formatApiError(cause) }));
        }}>{state.busy ? <Spinner /> : <Icon name="spark" size={14} />} {answer ? "Again" : "Summarise"}</Button>
      </div>
      <div aria-live="polite" className="stack">
        {state.error ? <Alert tone="error">{state.error}</Alert> : null}
        {answer ? (
          <>
            <p>{answer.summary}</p>
            {answer.nextStep ? <p><strong>Next:</strong> {answer.nextStep}</p> : null}
            {answer.suggestions.length ? <ul>{answer.suggestions.map((s) => <li key={s}>{s}</li>)}</ul> : null}
          </>
        ) : null}
      </div>
      <p className="muted small">{answer ? "Written by AI. Check it before you rely on it." : `Sends this record and its timeline, without email addresses, phone numbers and links, to ${config.assist.host ?? "your AI provider"}.`}</p>
    </section>
  );
}

/** Turns "leads from India without a call" into conditions that can be checked and changed. */
export function AssistFilter({ object, onFilter }: { object: string; onFilter: (filter: Group) => void }) {
  const { config } = useCrm();
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ tone?: "error"; text: string } | null>(null);
  if (!config.assist) return null;
  return (
    <form className="stack" onSubmit={(e) => {
      e.preventDefault();
      setBusy(true);
      setNote(null);
      crm.draftFilter(object, text.trim()).then((drafted) => {
        onFilter(asGroup(drafted.filter));
        setNote(drafted.unclear ? { text: `Left out: ${drafted.unclear}` } : null);
      }, (cause) => setNote({ tone: "error", text: formatApiError(cause) })).finally(() => setBusy(false));
    }}>
      <div className="quick-add">
        <input className="input" aria-label="Describe the records" placeholder="Describe the records, e.g. new leads from India without activity this week" maxLength={500} value={text} onChange={(e) => setText(e.target.value)} />
        <Button size="sm" type="submit" disabled={busy || !text.trim()}>{busy ? <Spinner /> : <Icon name="spark" size={14} />} Build filter</Button>
      </div>
      {note ? <Alert tone={note.tone}>{note.text}</Alert> : null}
    </form>
  );
}
