"use client";

import { useParams } from "next/navigation";
import LinkRecord from "@/components/legacy/link-record";
import { RecordWorkspace } from "@/components/record-workspace";
import { objectInfo } from "@/lib/crm";

export default function ObjectRecordPage() {
  const { object, id } = useParams<{ object: string; id: string }>();
  const info = objectInfo(object);
  if (!info) return <LinkRecord />;
  return <RecordWorkspace key={id} object={info.object} id={id} listHref={`/objects/${info.path}`} listLabel={info.labelPlural} />;
}
