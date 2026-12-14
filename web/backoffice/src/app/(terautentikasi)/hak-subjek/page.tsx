import { AntreanHakSubjek } from "../../../komponen/hak-subjek/AntreanHakSubjek.tsx";
import { wajibSesi } from "../../../lib/server/sesi.ts";

export default async function HalamanHakSubjek() {
  const { csrfToken } = await wajibSesi();
  return <AntreanHakSubjek csrfToken={csrfToken} />;
}
