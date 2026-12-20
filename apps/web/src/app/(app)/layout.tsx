import { AppGate, AppShell } from "@/components/app-shell";
import { CrmProvider } from "@/hooks/useCrm";
import { LookupProvider } from "@/hooks/useLookups";

export default function AppLayout({ children }: { children: React.ReactNode }) {
  return (
    <AppGate>
      <LookupProvider>
        <CrmProvider>
          <AppShell>{children}</AppShell>
        </CrmProvider>
      </LookupProvider>
    </AppGate>
  );
}
