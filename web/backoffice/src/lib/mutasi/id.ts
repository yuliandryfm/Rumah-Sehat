const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** UUID nil: pasti tidak ada, jadi API menjawab 404 dan halaman menampilkan "tidak ditemukan". */
const UUID_NIL = "00000000-0000-0000-0000-000000000000";

/** ID dari URL yang bukan UUID tidak pernah diteruskan ke API. */
export function idAman(id: string): string {
  return UUID.test(id) ? id : UUID_NIL;
}
