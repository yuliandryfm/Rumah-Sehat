import { FormAlokasi } from "../../../../../komponen/mutasi/FormAlokasi.tsx";
import { idAman } from "../../../../../lib/mutasi/id.ts";
import { wajibSesi } from "../../../../../lib/server/sesi.ts";

/** Alokasi mutasi ke invoice (US-1910 AC1a, AC2, AC3). Otorisasi di API Rust. */
export default async function HalamanAlokasiMutasi({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  return <FormAlokasi csrfToken={csrfToken} entryId={idAman(id)} />;
}
