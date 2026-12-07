/** Inisial avatar: huruf pertama dua kata pertama nama (kepala member area, daftar peserta). */
export function inisial(nama: string): string {
  return nama
    .trim()
    .split(/\s+/)
    .slice(0, 2)
    .map((k) => k.charAt(0).toUpperCase())
    .join("");
}
