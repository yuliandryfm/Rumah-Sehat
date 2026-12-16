import { DetailPenutupan } from "../../../../komponen/penyelesaian/DetailPenutupan.tsx";
import { idAman } from "../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

/** Detail pengajuan penutupan manual (US-1925 AC6–AC8). Otorisasi di API Rust. */
export default async function HalamanDetailPenutupan({
  params,
  searchParams,
}: {
  params: Promise<{ id: string }>;
  searchParams: Promise<Record<string, string | string[] | undefined>>;
}) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  const q = await searchParams;
  return <DetailPenutupan csrfToken={csrfToken} closureId={idAman(id)} baru={q["baru"] === "1"} />;
}
