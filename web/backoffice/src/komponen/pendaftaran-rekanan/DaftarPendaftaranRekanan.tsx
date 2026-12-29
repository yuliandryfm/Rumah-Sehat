"use client";

import { Alert, Badge, Card, Icon, TextField } from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useMemo, useState } from "react";
import { buatKlienPendaftaranRekanan, type Gagal, type KlienPendaftaranRekanan, type RingkasanPendaftaran } from "../../lib/pendaftaran-rekanan/klien.ts";
import { labelJenis, statusRekanan, type StatusRekanan } from "../../lib/pendaftaran-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman, UbinKaca } from "../Halaman.tsx";
import { SyaratTampil } from "./SyaratTampil.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarPendaftaranRekananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienPendaftaranRekanan;
}

const FILTER: readonly { readonly nilai: StatusRekanan | "semua"; readonly label: string }[] = [
  { nilai: "semua", label: "Semua status" },
  { nilai: "pending_verification", label: "Menunggu verifikasi" },
  { nilai: "active", label: "Aktif" },
  { nilai: "inactive", label: "Nonaktif" },
  { nilai: "rejected", label: "Ditolak" },
];

/**
 * Daftar rekanan untuk Verifikator (US-205 AC1, design guideline D-C04 butir 1): status (Menunggu verifikasi, Aktif,
 * Nonaktif, Ditolak) dan tiga syarat tampil sebagai daftar centang bertulisan. Tombol utama "Daftarkan rekanan".
 * Ponsel: kolom jenis dan tanggal pindah ke baris kecil di sel nama (pola US-1916). Otorisasi tetap di API Rust.
 */
export function DaftarPendaftaranRekanan({ csrfToken, klien }: DaftarPendaftaranRekananProps) {
  const api = useMemo(() => klien ?? buatKlienPendaftaranRekanan(csrfToken), [klien, csrfToken]);
  const idStatus = useId();
  const [item, setItem] = useState<readonly RingkasanPendaftaran[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [cari, setCari] = useState("");
  const [status, setStatus] = useState<StatusRekanan | "semua">("semua");

  useEffect(() => {
    void api.daftar().then((h) => {
      if (h.ok) setItem(h.data);
      else setGalat(h);
    });
  }, [api]);

  const tampil = useMemo(() => {
    if (item === null) return null;
    const q = cari.trim().toLowerCase();
    return item.filter(
      (r) =>
        (status === "semua" || r.lifecycle_status === status) &&
        (q === "" || `${r.display_name} ${r.legal_name} ${r.city_name} ${r.province_name}`.toLowerCase().includes(q)),
    );
  }, [item, cari, status]);
  const menunggu = item?.filter((r) => r.lifecycle_status === "pending_verification").length ?? 0;
  const aktif = item?.filter((r) => r.lifecycle_status === "active").length ?? 0;

  return (
    <Halaman
      judul="Pendaftaran rekanan"
      remah={<span>Verifikasi</span>}
      bantu="Klinik, lab, apotek, toko kecantikan, dan toko alat kesehatan rekanan. Rekanan baru berstatus Menunggu verifikasi dan baru tampil untuk pasien setelah tiga syarat terpenuhi."
      samping={
        <div className="bo-ubin-baris">
          {item === null ? null : (
            <>
              <UbinKaca label="Menunggu verifikasi">{menunggu}</UbinKaca>
              <UbinKaca label="Aktif">{aktif}</UbinKaca>
            </>
          )}
          <Link className="rs-btn rs-btn--primary" href="/pendaftaran-rekanan/baru" prefetch={false}>
            <Icon name="add" size={18} />
            Daftarkan rekanan
          </Link>
        </div>
      }
    >
      <div className="bo-filter-baris" role="search">
        <div className="bo-filter bo-filter--lebar">
          <TextField label="Cari nama rekanan atau kota" value={cari} maxLength={100} onChange={(e) => { setCari(e.target.value); }} />
        </div>
        <div className="bo-filter rs-field">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select id={idStatus} className="rs-field__input" value={status} onChange={(e) => { setStatus(e.target.value as StatusRekanan | "semua"); }}>
            {FILTER.map((f) => (
              <option key={f.nilai} value={f.nilai}>
                {f.label}
              </option>
            ))}
          </select>
        </div>
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Daftar rekanan gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {tampil === null && galat === null ? (
        <Card loading aria-label="Memuat rekanan" />
      ) : tampil !== null && tampil.length === 0 ? (
        <Card>
          <h2>Tidak ada rekanan</h2>
          <p>
            {item !== null && item.length === 0
              ? "Belum ada rekanan terdaftar. Mulai dengan Daftarkan rekanan."
              : "Tidak ada rekanan yang cocok dengan pencarian atau status."}
          </p>
        </Card>
      ) : tampil === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel bo-tabel--rekanan">
            <caption className="bo-sr">Pendaftaran rekanan</caption>
            <thead>
              <tr>
                <th scope="col">Rekanan</th>
                <th scope="col">Status</th>
                <th scope="col" className="bo-dp-opsional">
                  Syarat tampil
                </th>
                <th scope="col" className="bo-dp-opsional">
                  Didaftarkan
                </th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {tampil.map((r) => {
                const st = statusRekanan(r.lifecycle_status);
                const jenis = r.also_outlet ? `${labelJenis(r.partner_type)} + outlet` : labelJenis(r.partner_type);
                return (
                  <tr key={r.partner_id}>
                    <th scope="row">
                      <strong>{r.display_name}</strong>
                      <span className="bo-sub">
                        {jenis} · {r.city_name}
                      </span>
                      <span className="bo-sub bo-dp-ponsel">Didaftarkan {formatWib(r.registered_at)}</span>
                    </th>
                    <td>
                      <Badge tone={st.tone}>{st.label}</Badge>
                      {r.lifecycle_status === "pending_verification" && r.reverification_requested_at !== null && r.reverification_requested_at !== undefined ? (
                        <span className="bo-sub">Verifikasi ulang</span>
                      ) : null}
                    </td>
                    <td className="bo-dp-opsional">
                      <SyaratTampil
                        dokumen={r.conditions.documents_approved}
                        margin={r.conditions.margin_configured}
                        integrasi={r.conditions.integration_active}
                      />
                    </td>
                    <td className="bo-dp-opsional">{formatWib(r.registered_at)}</td>
                    <td className="bo-kanan">
                      <Link
                        className="bo-tautan-baris"
                        href={`/pendaftaran-rekanan/${r.partner_id}`}
                        prefetch={false}
                        aria-label={`Buka pendaftaran ${r.display_name}`}
                      >
                        Lihat
                        <Icon name="chevron_right" size={16} />
                      </Link>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          <div className="bo-kaki-tabel">
            <span>{tampil.length} rekanan</span>
            <span>Terbaru di atas</span>
          </div>
        </div>
      )}
    </Halaman>
  );
}
