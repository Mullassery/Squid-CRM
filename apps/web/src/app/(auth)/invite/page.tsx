"use client";

import { useEffect, useState } from "react";
import Link from "next/link";
import { authApi, formatApiError } from "@/lib/api";
import { useSession } from "@/hooks/useSession";
import { Alert, Button, Field, Spinner } from "@/components/ui";

type Invitation = Awaited<ReturnType<typeof authApi.invitation>>;

export default function InvitePage() {
  const { joinWorkspace } = useSession();
  // After `#`, so the token is never sent with the page request.
  const [token, setToken] = useState("");
  const [invitation, setInvitation] = useState<Invitation | null>(null);
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);

  useEffect(() => {
    const value = window.location.hash.slice(1);
    authApi
      .invitation(value)
      .then((found) => {
        setToken(value);
        setInvitation(found);
      })
      .catch((cause) => setError(formatApiError(cause)))
      .finally(() => setBusy(false));
  }, []);

  async function onSubmit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await joinWorkspace(token, password);
    } catch (cause) {
      setError(formatApiError(cause));
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="auth-card">
      <div className="auth-brand">
        <span className="brand-mark">S</span>
        <div>
          <div className="brand-name">Squid-CRM</div>
          <div className="brand-workspace">{invitation?.workspaceName ?? "Invitation"}</div>
        </div>
      </div>
      <h1>{invitation ? `Join ${invitation.workspaceName}` : "Invitation"}</h1>
      {invitation ? (
        <p className="auth-sub">
          You join as {invitation.roleLabel} with {invitation.email}.
        </p>
      ) : null}
      {error ? <Alert tone="error">{error}</Alert> : null}
      {invitation ? (
        <form className="auth-form" onSubmit={onSubmit}>
          <Field
            label={invitation.hasAccount ? "Your password" : "Choose a password"}
            required
            help={invitation.hasAccount ? "This address already has an account." : "At least 8 characters."}
          >
            <input
              className="input"
              type="password"
              aria-label="Password"
              autoComplete={invitation.hasAccount ? "current-password" : "new-password"}
              minLength={invitation.hasAccount ? undefined : 8}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              required
            />
          </Field>
          <Button type="submit" variant="primary" disabled={busy}>
            {busy ? <Spinner /> : null}
            Join
          </Button>
        </form>
      ) : null}
      <div className="auth-footer">
        <Link href="/signin">Sign in</Link>
      </div>
    </div>
  );
}
