import { Icon, JALUR_LOGO, type IconName } from "@rs/ui";
import { useId, type ReactNode } from "react";
import type { ButirKatalog, JenisPaket } from "../../lib/katalog/klien.ts";
import { formatRupiah, teksKapasitas } from "../../lib/katalog/model.ts";

/** Ikon pengganti gambar per jenis paket (Material Symbols, `web/packages/ui/src/Icon.tsx`). */
export const IKON_JENIS_PAKET: Readonly<Record<JenisPaket, IconName>> = {
  mass_vaccination: "vaccines",
  mass_mcu: "stethoscope",
  mass_lab: "science",
};

/** Label singkat jenis paket untuk chip di atas gambar (singkatan label kelompok di `lib/katalog/model.ts`). */
export const LABEL_CHIP_JENIS: Readonly<Record<JenisPaket, string>> = {
  mass_vaccination: "Vaksinasi",
  mass_mcu: "MCU",
  mass_lab: "Lab",
};

export interface KartuPaketProps {
  readonly butir: ButirKatalog;
  /** Aksi utama di kaki kartu (katalog: tautan "Pilih paket"; wizard kelak: pilihan langkah 1). */
  readonly aksi: ReactNode;
  /**
   * Gambar paket (tinggi 160px, `object-fit: cover`). URL objek gambar paket per jenis layanan dari Super Admin (KEPUTUSAN-1471,
   * `image_url` katalog); tanpa nilai tampil panel bernuansa merek
   * dengan ikon jenis paket. Gambar dekoratif (`alt=""`): nama paket selalu tampil sebagai teks.
   */
  readonly imageUrl?: string | undefined;
  /**
   * Pengganti gambar selain ikon jenis paket (langkah 1 wizard: seni layanan per jenis, KEPUTUSAN-1471, sampai gambar
   * dari Super Admin tersedia). Dekoratif; dipakai hanya bila `imageUrl` kosong.
   */
  readonly pengganti?: ReactNode;
  /** Tingkat judul kartu; bawaan 3 (di bawah judul kelompok h2). */
  readonly headingLevel?: 2 | 3 | 4;
}

/**
 * Kartu paket gaya OTA (permintaan user, Telegram 2026-12-07 01:51 UTC: "semacam kita pesan hotel di OTA"): area gambar
 * setinggi 160px di atas (chip jenis paket dan "Dapat di kantor" menempel di gambar), nama paket, rekanan dan kota, fakta utama dari data katalog yang sudah ada (kapasitas peserta, lokasi
 * on-site, isi paket), harga per peserta menonjol di kaki (KEPUTUSAN-736: satu angka per peserta, dihitung server), dan
 * satu aksi. Dipakai katalog dan langkah 1 wizard pesanan yang akan datang.
 */
export function KartuPaket({ butir, aksi, imageUrl, pengganti, headingLevel = 3 }: KartuPaketProps) {
  const id = useId();
  const Judul = headingLevel === 2 ? "h2" : headingLevel === 3 ? "h3" : "h4";
  const adaGambar = imageUrl !== undefined && imageUrl.length > 0;
  return (
    <article className="kp-kartu-paket" aria-labelledby={`${id}-judul`}>
      <div className="kp-kartu-paket__media" data-gambar={adaGambar ? "ada" : "pengganti"}>
        {adaGambar ? (
          <img src={imageUrl} alt="" loading="lazy" decoding="async" />
        ) : pengganti !== undefined ? (
          pengganti
        ) : (
          <>
            <svg className="kp-kartu-paket__pola" viewBox="0 0 64 64" aria-hidden="true" focusable="false">
              <path d={JALUR_LOGO.rumah} />
              <path d={JALUR_LOGO.daun} />
            </svg>
            <Icon name={IKON_JENIS_PAKET[butir.package_kind]} size={40} />
          </>
        )}
        <span className="kp-kartu-paket__chip kp-kartu-paket__chip--jenis">
          <span className="rs-sr-only">Jenis layanan: </span>
          {LABEL_CHIP_JENIS[butir.package_kind]}
        </span>
        {butir.onsite_available ? (
          <span className="kp-kartu-paket__chip kp-kartu-paket__chip--onsite">
            <Icon name="domain" size={16} />
            <span>
              Dapat di kantor<span className="rs-sr-only"> perusahaan</span>
            </span>
          </span>
        ) : null}
      </div>
      <div className="kp-kartu-paket__isi">
        <Judul id={`${id}-judul`} className="kp-kartu-paket__judul">
          {butir.service_name}
        </Judul>
        <p className="kp-kartu-paket__penyedia">
          <Icon name="storefront" size={16} />
          <span>
            <span className="rs-sr-only">Provider: </span>
            <strong className="kp-kartu-paket__provider">{butir.partner_name}</strong>
            <span className="kp-kartu-paket__lokasi">
              {butir.partner_city}, {butir.partner_province}
            </span>
          </span>
        </p>
        {butir.service_description === null || butir.service_description === undefined || butir.service_description === "" ? null : (
          <p className="kp-kartu-paket__deskripsi">{butir.service_description}</p>
        )}
        <ul className="kp-kartu-paket__fakta" aria-label="Keterangan layanan">
          <li>
            <Icon name="group" size={16} />
            <span>{teksKapasitas(butir)}</span>
          </li>
        </ul>
      </div>
      <div className="kp-kartu-paket__kaki">
        <p className="kp-kartu-paket__harga">
          <span className="kp-kartu-paket__label-harga">Harga per peserta</span>
          <span className="kp-kartu-paket__nilai-harga">{formatRupiah(butir.unit_price_idr)}</span>
        </p>
        {aksi}
      </div>
    </article>
  );
}
