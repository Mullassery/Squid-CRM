"use client";

import { useParams } from "next/navigation";
import { RecordWorkspace } from "@/components/record-workspace";
import { useCustomObject } from "@/hooks/useCustomObject";

export default function CustomRecordPage() {
  const { object, id } = useParams<{ object: string; id: string }>();
  const { data } = useCustomObject(object);
  return <RecordWorkspace key={id} object={object} id={id} listHref={`/custom/${object}`} listLabel={data?.labelPlural ?? "Records"} />;
}
