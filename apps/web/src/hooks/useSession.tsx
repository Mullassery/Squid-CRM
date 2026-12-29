"use client";

import { createContext, useCallback, useContext, useEffect, useMemo, useState } from "react";
import { useRouter } from "next/navigation";
import { ApiError, authApi, formatApiError } from "@/lib/api";
import type { Session } from "@/lib/types";

interface SessionContextValue {
  session: Session | null;
  loading: boolean;
  error: string | null;
  signIn: (email: string, password: string) => Promise<void>;
  signUp: (email: string, password: string, workspaceName: string) => Promise<void>;
  joinWorkspace: (token: string, password: string) => Promise<void>;
  signOut: () => Promise<void>;
  refresh: () => Promise<void>;
}

const SessionContext = createContext<SessionContextValue | null>(null);

export function SessionProvider({ children }: { children: React.ReactNode }) {
  const router = useRouter();
  const [session, setSession] = useState<Session | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const next = await authApi.me();
      setSession(next);
      setError(null);
    } catch (cause) {
      setSession(null);
      if (cause instanceof ApiError && [401, 403].includes(cause.status)) {
        // Revoked or expired; the API answers 403 without a session. The cookie has to go too: while it is there,
        // the proxy sends the sign-in page back here.
        await authApi.signout().catch(() => undefined);
        setError(null);
      } else {
        setError(formatApiError(cause));
      }
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    // Visitors of a web form have no session to ask for.
    if (window.location.pathname.startsWith("/f/")) return;
    void refresh();
  }, [refresh]);

  const signIn = useCallback(
    async (email: string, password: string) => {
      setError(null);
      try {
        await authApi.signin(email, password);
        const next = await authApi.me();
        setSession(next);
        router.replace("/dashboard");
      } catch (cause) {
        const message = formatApiError(cause);
        setError(message);
        throw new Error(message);
      }
    },
    [router],
  );

  const signUp = useCallback(
    async (email: string, password: string, workspaceName: string) => {
      setError(null);
      try {
        await authApi.signup(email, password, workspaceName);
        const next = await authApi.me();
        setSession(next);
        router.replace("/dashboard");
      } catch (cause) {
        const message = formatApiError(cause);
        setError(message);
        throw new Error(message);
      }
    },
    [router],
  );

  const joinWorkspace = useCallback(
    async (token: string, password: string) => {
      try {
        await authApi.acceptInvitation(token, password);
        setSession(await authApi.me());
        router.replace("/dashboard");
      } catch (cause) {
        throw new Error(formatApiError(cause));
      }
    },
    [router],
  );

  const signOut = useCallback(async () => {
    try {
      await authApi.signout();
    } finally {
      setSession(null);
      router.replace("/signin");
    }
  }, [router]);

  const value = useMemo(
    () => ({ session, loading, error, signIn, signUp, joinWorkspace, signOut, refresh }),
    [session, loading, error, signIn, signUp, joinWorkspace, signOut, refresh],
  );

  return <SessionContext.Provider value={value}>{children}</SessionContext.Provider>;
}

export function useSession(): SessionContextValue {
  const context = useContext(SessionContext);
  if (!context) {
    throw new Error("useSession must be used within SessionProvider");
  }
  return context;
}
