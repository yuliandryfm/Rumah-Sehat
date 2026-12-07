import { BrandLogo, JALUR_LOGO } from "@rs/ui";

/**
 * Logo Ruang Sehat (lambang rumah-daun) untuk situs. Jalur dan warna hanya di satu sumber, `web/packages/ui`
 * (`JALUR_LOGO`, `BrandLogo`), dipakai bersama web korporat; berkas sumbernya paket desain user (CR-042; salinan di
 * `docs/design/aset/logo-ruang-sehat.svg`, jalur identik, diperiksa di tampilan-cr042.test.tsx). Dekoratif
 * (`aria-hidden`): nama merek selalu ada sebagai teks di sebelahnya.
 */
export { JALUR_LOGO };

export function Logo({ kelas = "situs-logo__tanda" }: { kelas?: string }) {
  return <BrandLogo className={kelas} />;
}
