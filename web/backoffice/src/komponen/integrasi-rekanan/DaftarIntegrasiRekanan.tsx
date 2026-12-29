"use client";

import { Alert, Badge, Card, Icon, TextField, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useEffect, useId, useMemo, useState } from "react";
import { buatKlienIntegrasi, type Gagal, type KlienIntegrasi, type Pemantauan } from "../../lib/integrasi-rekanan/klien.ts";
import { badgeIntegrasi, lamaSejak, waktuWib, type StatusIntegrasi } from "../../lib/integrasi-rekanan/model.ts";
import { labelJenis, labelSumber } from "../../lib/pendaftaran-rekanan/model.ts";
import { Halaman, UbinKaca } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarIntegrasiRekananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienIntegrasi;
}

const FILTER: readonly { readonly nilai: StatusIntegrasi | "semua"; readonly label: string }[] = [
  { nilai: "semua", label: "Semua status" },
  { nilai: "disrupted", label: "Terganggu" },
  { nilai: "active", label: "Aktif" },
  { nilai: "testing", label: "Uji coba" },
  { nilai: "not_started", label: "Belum dimulai" },
  { nilai: "inactive", label: "Nonaktif" },
];

/**
 * Pemantauan integrasi rekanan (US-1405 AC1-AC3, D-C09): tabel rekanan dengan badge status integrasi bertulisan, waktu
 * sinkron terakhir berhasil, dan jumlah galat 24 jam; rekanan Terganggu diperingatkan di atas tabel (AC2); jumlah klinik
 * dan lab terintegrasi (KPI-03/KPI-04, AC3). Untuk Super Admin dan Verifikator; otorisasi tetap di API Rust.
 */
export function DaftarIntegrasiRekanan({ csrfToken, klien }: DaftarIntegrasiRekananProps) {
  const api = useMemo(() => klien ?? buatKlienIntegrasi(csrfToken), [klien, csrfToken]);
  const idStatus = useId();
  const [data, setData] = useState<Pemantauan | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [cari, setCari] = useState("");
  const [status, setStatus] = useState<StatusIntegrasi | "semua">("semua");

  useEffect(() => {
    void api.daftar().then((h) => {
      if (h.ok) setData(h.data);
      else setGalat(h);
    });
  }, [api]);

  const tampil = useMemo(() => {
    if (data === null) return null;
    const q = cari.trim().toLowerCase();
    return data.partners.filter(
      (r) => (status === "semua" || r.integration_status === status) && (q === "" || `${r.display_name} ${r.legal_name} ${r.city_name}`.toLowerCase().includes(q)),
    );
  }, [data, cari, status]);
  const terganggu = data?.partners.filter((r) => r.integration_status === "disrupted") ?? [];

  return (
    <Halaman
      judul="Pemantauan integrasi"
      remah={<span>Portal Rekanan</span>}
      bantu={
        data === null
          ? "Status integrasi data dengan sistem tiap rekanan, sinkron terakhir yang berhasil, dan galat 24 jam terakhir."
          : `Status integrasi data dengan sistem tiap rekanan, sinkron terakhir yang berhasil, dan galat 24 jam terakhir. Rekanan Aktif yang tidak berhasil sinkron sama sekali selama ${String(data.disrupted_after_minutes)} menit sejak galat pertama menjadi Terganggu dan tidak tampil untuk pasien sampai sinkron kembali berhasil.`
      }
      {...(data === null
        ? {}
        : {
            samping: (
              <div className="bo-ubin-baris">
                <UbinKaca label="Klinik terintegrasi">{data.integrated.clinics}</UbinKaca>
                <UbinKaca label="Lab terintegrasi">{data.integrated.labs}</UbinKaca>
              </div>
            ),
          })}
    >
      {terganggu.length === 0 ? null : (
        <Alert variant="warning" title={`${String(terganggu.length)} rekanan berstatus Terganggu`}>
          {terganggu
            .slice(0, 3)
            .map((r) => r.display_name)
            .join(", ")}
          {terganggu.length > 3 ? `, dan ${String(terganggu.length - 3)} lainnya` : ""}. Tidak ada sinkron yang berhasil selama{" "}
          {String(data?.disrupted_after_minutes ?? 30)} menit. Rekanan ini tidak tampil untuk pasien; status kembali Aktif otomatis setelah sinkron berhasil.
          Hubungi tim teknis rekanan bila galat berlanjut.
        </Alert>
      )}
      <div className="bo-filter-baris" role="search">
        <div className="bo-filter bo-filter--lebar">
          <TextField label="Cari nama rekanan atau kota" value={cari} maxLength={100} onChange={(e) => { setCari(e.target.value); }} />
        </div>
        <div className="bo-filter rs-field">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status integrasi
          </label>
          <select id={idStatus} className="rs-field__input" value={status} onChange={(e) => { setStatus(e.target.value as StatusIntegrasi | "semua"); }}>
            {FILTER.map((f) => (
              <option key={f.nilai} value={f.nilai}>
                {f.label}
              </option>
            ))}
          </select>
        </div>
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Pemantauan integrasi gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {tampil === null && galat === null ? (
        <Card loading aria-label="Memuat pemantauan integrasi" />
      ) : tampil !== null && tampil.length === 0 ? (
        <Card>
          <h2>Tidak ada rekanan</h2>
          <p>{cari.trim() === "" && status === "semua" ? "Belum ada rekanan terdaftar." : "Tidak ada rekanan yang cocok dengan pencarian atau status."}</p>
        </Card>
      ) : tampil === null || data === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Pemantauan integrasi rekanan</caption>
            <thead>
              <tr>
                <th scope="col">Rekanan</th>
                <th scope="col">Status integrasi</th>
                <th scope="col" className="rs-kol-lebar">
                  Sinkron terakhir berhasil
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Galat 24 jam
                </th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {tampil.map((r) => {
                const b = badgeIntegrasi(r.integration_status);
                const gagalSejak = lamaSejak(r.failing_since, data.as_of);
                return (
                  <tr key={r.partner_id}>
                    <th scope="row">
                      <strong>{r.display_name}</strong>
                      <span className="bo-sub">
                        {labelJenis(r.partner_type)} · {r.city_name} · {labelSumber(r.system_source)}
                      </span>
                      <RingkasPonsel
                        butir={[
                          { label: "Sinkron terakhir", nilai: waktuWib(r.last_success_at) },
                          { label: "Galat 24 jam", nilai: String(r.error_count_24h) },
                        ]}
                      />
                    </th>
                    <td>
                      <Badge tone={b.tone}>{b.label}</Badge>
                      {gagalSejak === null ? null : <span className="bo-sub">Gagal terus {gagalSejak}</span>}
                    </td>
                    <td className="rs-kol-lebar">
                      <span className={r.last_success_at === null ? "bo-sub" : "bo-angka"}>{waktuWib(r.last_success_at)}</span>
                    </td>
                    <td className="bo-kanan rs-kol-lebar">
                      <span className="bo-angka">{r.error_count_24h}</span>
                    </td>
                    <td className="bo-kanan">
                      <Link
                        className="bo-tautan-baris"
                        href={`/integrasi-rekanan/${r.partner_id}`}
                        prefetch={false}
                        aria-label={`Buka integrasi ${r.display_name}`}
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
            <span>Data per {waktuWib(data.as_of)}</span>
          </div>
        </div>
      )}
    </Halaman>
  );
}
