"use client";

import { useState } from "react";
import { useParams } from "next/navigation";
import { api, ApiError, formatApiError } from "@/lib/api";
import { useAsyncData } from "@/hooks/useAsyncData";
import { Alert, Button, EmptyState, LoadingBlock, Spinner } from "@/components/ui";

interface PublicForm {
  title: string;
  intro: string | null;
  fields: { key: string; label: string; required?: boolean }[];
  consentText: string | null;
  consentRequired: boolean;
  privacyUrl: string | null;
  token: string;
}
const TYPES: Record<string, string> = { email: "email", phone: "tel" };
const FILL: Record<string, string> = { firstName: "given-name", lastName: "family-name", email: "email", phone: "tel", companyName: "organization", jobTitle: "organization-title", website: "url", country: "country-name" };

/** A web form as its visitors see it. Nobody is signed in here. */
export default function WebFormPage() {
  const { id } = useParams<{ id: string }>();
  const { data: form, error, reload } = useAsyncData(() => api.get<PublicForm>(`/public/forms/${encodeURIComponent(id)}`), [id]);
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [consent, setConsent] = useState(false);
  const [fax, setFax] = useState("");
  const [busy, setBusy] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);

  async function send(event: React.FormEvent) {
    event.preventDefault();
    if (!form) return;
    setBusy(true);
    setFailed(null);
    try {
      const reply = await api.post<{ message: string }>(`/public/forms/${encodeURIComponent(id)}`, {
        token: form.token, answers, consent, fax, pageUrl: document.referrer || window.location.href,
      });
      setDone(reply.message);
    } catch (cause) {
      setFailed(formatApiError(cause));
      // A used or old page gets a fresh token; what was typed stays.
      if (cause instanceof ApiError && [400, 409].includes(cause.status)) reload();
    } finally {
      setBusy(false);
    }
  }

  if (!form) {
    return <main className="auth-shell">{error ? <EmptyState icon="file" title="This form is not available" description="It may have been closed. Please contact the company another way." /> : <LoadingBlock />}</main>;
  }
  return (
    <main className="auth-shell">
      <div className="auth-card">
        <h1>{form.title}</h1>
        {done ? <div role="status"><Alert tone="success">{done}</Alert></div> : (
          <>
            {form.intro ? <p className="auth-sub web-form-intro">{form.intro}</p> : null}
            {failed ? <div role="alert"><Alert tone="error">{failed}</Alert></div> : null}
            <form className="auth-form" onSubmit={(e) => void send(e)}>
              {form.fields.map((field) => (
                <div key={field.key} className="field">
                  <label className="label" htmlFor={`f-${field.key}`}>{field.label}{field.required ? <span className="req" aria-hidden> *</span> : null}</label>
                  {field.key === "description" ? (
                    <textarea id={`f-${field.key}`} className="textarea" required={field.required} maxLength={5000} value={answers[field.key] ?? ""} onChange={(e) => setAnswers({ ...answers, [field.key]: e.target.value })} />
                  ) : (
                    <input id={`f-${field.key}`} className="input" type={TYPES[field.key] ?? "text"} autoComplete={FILL[field.key]} required={field.required} maxLength={300} value={answers[field.key] ?? ""} onChange={(e) => setAnswers({ ...answers, [field.key]: e.target.value })} />
                  )}
                </div>
              ))}
              <div className="web-form-trap" aria-hidden><label>Fax <input tabIndex={-1} autoComplete="off" value={fax} onChange={(e) => setFax(e.target.value)} /></label></div>
              {form.consentText ? <label className="web-form-consent"><input type="checkbox" required={form.consentRequired} checked={consent} onChange={(e) => setConsent(e.target.checked)} /> <span>{form.consentText}</span></label> : null}
              {form.privacyUrl ? <p className="muted small">We use your details to answer you. <a className="text-link" href={form.privacyUrl} target="_blank" rel="noreferrer noopener">Privacy notice</a></p> : null}
              <Button type="submit" variant="primary" disabled={busy}>{busy ? <Spinner /> : null} Send</Button>
            </form>
          </>
        )}
      </div>
    </main>
  );
}
