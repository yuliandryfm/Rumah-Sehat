"use client";

import { Alert, Badge, Button, Card, Icon } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { buatKlienVerifikasiNakes, type Gagal, type ItemAntreanNakes, type KlienVerifikasiNakes } from "../../lib/verifikasi-nakes/klien.ts";
import { FILTER_STATUS, PROFESI, labelProfesi, statusNakes, type Profesi, type StatusNakes } from "../../lib/verifikasi-nakes/model.ts";
import { formatTanggal } from "../../lib/pendaftaran-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { SyaratPersetujuan } from "./SyaratPersetujuan.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarVerifikasiNakesProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienVerifikasiNakes;
}

/**
 * Antrean verifikasi tenaga kesehatan untuk Verifikator (US-203 AC1): bawaan Menunggu verifikasi, terlama di atas,
 * filter status dan profesi, halaman berikutnya lewat cursor. Kolom kelengkapan berkas dan konfirmasi afiliasi membantu
 * memilih pengajuan yang siap diputuskan. Nomor STR/SIP tidak tampil di antrean. Otorisasi tetap di API Rust.
 */
export function DaftarVerifikasiNakes({ csrfToken, klien }: DaftarVerifikasiNakesProps) {
  const api = useMemo(() => klien ?? buatKlienVerifikasiNakes(csrfToken), [klien, csrfToken]);
  const idStatus = useId();
  const idProfesi = useId();
  const [status, setStatus] = useState<StatusNakes>("pending");
  const [profesi, setProfesi] = useState<Profesi | null>(null);
  const [item, setItem] = useState<readonly ItemAntreanNakes[] | null>(null);
  const [berikut, setBerikut] = useState<string | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [memuat, setMemuat] = useState(false);

  const muat = useCallback(
    async (cursor: string | null) => {
      setMemuat(true);
      const h = await api.antrean({ status, profesi, cursor });
      setMemuat(false);
      if (!h.ok) {
        setGalat(h);
        return;
      }
      setGalat(null);
      setItem((lama) => (cursor === null || lama === null ? h.data.items : [...lama, ...h.data.items]));
      setBerikut(h.data.nextCursor);
    },
    [api, status, profesi],
  );

  useEffect(() => {
    setItem(null);
    void muat(null);
  }, [muat]);

  return (
    <Halaman
      judul="Verifikasi tenaga kesehatan"
      remah={<span>Verifikasi</span>}
      bantu="Dokter, psikolog, fisioterapis, dan tenaga medis yang mendaftar lewat aplikasi tenaga kesehatan. Periksa STR, SIP, dan dokumen penugasan, catat konfirmasi afiliasi dari klinik penaung, lalu setujui atau tolak."
    >
      <div className="bo-filter-baris" role="search">
        <div className="bo-filter rs-field">
          <label className="rs-field__label" htmlFor={idStatus}>
            Status
          </label>
          <select id={idStatus} className="rs-field__input" value={status} onChange={(e) => { setStatus(e.target.value as StatusNakes); }}>
            {FILTER_STATUS.map((f) => (
              <option key={f.nilai} value={f.nilai}>
                {f.label}
              </option>
            ))}
          </select>
        </div>
        <div className="bo-filter rs-field">
          <label className="rs-field__label" htmlFor={idProfesi}>
            Profesi
          </label>
          <select
            id={idProfesi}
            className="rs-field__input"
            value={profesi ?? ""}
            onChange={(e) => { setProfesi(e.target.value === "" ? null : (e.target.value as Profesi)); }}
          >
            <option value="">Semua profesi</option>
            {PROFESI.map((p) => (
              <option key={p.nilai} value={p.nilai}>
                {p.label}
              </option>
            ))}
          </select>
        </div>
      </div>
      {galat === null ? null : (
        <Alert variant="danger" title="Antrean gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {item === null && galat === null ? (
        <Card loading aria-label="Memuat antrean" />
      ) : item !== null && item.length === 0 ? (
        <Card>
          <h2>Tidak ada pengajuan</h2>
          <p>{status === "pending" ? "Belum ada tenaga kesehatan yang menunggu verifikasi." : "Tidak ada pengajuan dengan status dan profesi ini."}</p>
        </Card>
      ) : item === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel bo-tabel--rekanan">
            <caption className="bo-sr">Antrean verifikasi tenaga kesehatan</caption>
            <thead>
              <tr>
                <th scope="col">Tenaga kesehatan</th>
                <th scope="col">Status</th>
                <th scope="col" className="bo-dp-opsional">
                  Kesiapan
                </th>
                <th scope="col" className="bo-dp-opsional">
                  Mendaftar
                </th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {item.map((r) => {
                const st = statusNakes(r.verification_status);
                const klinik = r.clinic.display_name ?? "Klinik tidak ditemukan";
                return (
                  <tr key={r.health_worker_id}>
                    <th scope="row">
                      <strong>{r.full_name}</strong>
                      <span className="bo-sub">
                        {labelProfesi(r.profession)} · {klinik}
                      </span>
                      <span className="bo-sub bo-dp-ponsel">Mendaftar {formatWib(r.registered_at)}</span>
                    </th>
                    <td>
                      <Badge tone={st.tone}>{st.label}</Badge>
                    </td>
                    <td className="bo-dp-opsional">
                      <SyaratPersetujuan berkas={r.documents_complete} afiliasi={r.affiliation_recorded} />
                      {r.sip_expires_on === null || r.sip_expires_on === undefined ? null : (
                        <span className="bo-sub">SIP berlaku sampai {formatTanggal(r.sip_expires_on)}</span>
                      )}
                    </td>
                    <td className="bo-dp-opsional">{formatWib(r.registered_at)}</td>
                    <td className="bo-kanan">
                      <Link
                        className="bo-tautan-baris"
                        href={`/verifikasi-nakes/${r.health_worker_id}`}
                        prefetch={false}
                        aria-label={`Buka pengajuan ${r.full_name}`}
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
            <span>{item.length} pengajuan</span>
            <span>Terlama di atas</span>
          </div>
        </div>
      )}
      {berikut === null ? null : (
        <div>
          <Button variant="secondary" type="button" loading={memuat} loadingLabel="Memuat..." onClick={() => void muat(berikut)}>
            Muat berikutnya
          </Button>
        </div>
      )}
    </Halaman>
  );
}
