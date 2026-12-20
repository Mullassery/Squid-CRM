"use client";

import { Suspense } from "react";
import { useParams } from "next/navigation";
import LinkList from "@/components/legacy/link-list";
import { RecordsView } from "@/components/records-view";
import { LoadingBlock } from "@/components/ui";
import { objectInfo } from "@/lib/crm";

export default function ObjectListPage() {
  const { object } = useParams<{ object: string }>();
  const info = objectInfo(object);
  // Task and note targets are link tables, listed as they are stored.
  if (!info) return <LinkList />;
  return (
    <Suspense fallback={<LoadingBlock />}>
      <RecordsView key={info.object} object={info.object} />
    </Suspense>
  );
}
