"use client";

import { useParams, useRouter } from "next/navigation";
import LinkNew from "@/components/legacy/link-new";
import { RecordForm } from "@/components/record-dialog";
import { PageHeader } from "@/components/ui";
import { objectInfo } from "@/lib/crm";

export default function NewRecordPage() {
  const { object } = useParams<{ object: string }>();
  const router = useRouter();
  const info = objectInfo(object);
  if (!info) return <LinkNew />;
  return (
    <>
      <PageHeader title={`New ${info.label.toLowerCase()}`} />
      <div className="card card-body">
        <RecordForm object={info.object} onDone={(id) => router.replace(`/objects/${info.path}/${id}`)} onCancel={() => router.push(`/objects/${info.path}`)} />
      </div>
    </>
  );
}
