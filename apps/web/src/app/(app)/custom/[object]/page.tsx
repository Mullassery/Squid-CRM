"use client";

import { Suspense } from "react";
import Link from "next/link";
import { useParams } from "next/navigation";
import { RecordsView } from "@/components/records-view";
import { EmptyState, LoadingBlock } from "@/components/ui";
import { useCustomObject } from "@/hooks/useCustomObject";

export default function CustomObjectPage() {
  const { object } = useParams<{ object: string }>();
  const { data, loading, error } = useCustomObject(object);
  if (loading) return <LoadingBlock />;
  if (!data) {
    return <EmptyState icon="database" title="Object not found" description={error ?? undefined} action={<Link className="btn btn-primary" href="/settings/data">Custom objects</Link>} />;
  }
  return (
    <Suspense fallback={<LoadingBlock />}>
      <RecordsView key={data.nameSingular} object={data.nameSingular} title={data.labelPlural} singular={data.labelSingular} description={data.description ?? undefined} />
    </Suspense>
  );
}
