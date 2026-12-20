"use client";

import { Timeline } from "@/components/timeline";
import { PageHeader } from "@/components/ui";
import { useCrm } from "@/hooks/useCrm";

export default function ActivitiesPage() {
  const { version } = useCrm();
  return (
    <>
      <PageHeader title="Activities" description="Everything that happened across the workspace: notes, calls, meetings, emails, tasks, record changes and events from connected systems." />
      <Timeline version={version} />
    </>
  );
}
