import { DetailHakSubjek } from "../../../../komponen/hak-subjek/DetailHakSubjek.tsx";
import { wajibSesi } from "../../../../lib/server/sesi.ts";

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "Permintaan tidak ditemukan". */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

export default async function HalamanPermintaanHakSubjek({ params }: { params: Promise<{ id: string }> }) {
  const { csrfToken } = await wajibSesi();
  const { id } = await params;
  // ID yang bukan UUID tidak pernah diteruskan ke API.
  return <DetailHakSubjek csrfToken={csrfToken} requestId={UUID.test(id) ? id : UUID_NIL} />;
}
