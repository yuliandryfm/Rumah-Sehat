"use client";

import { Alert, Badge, Card, Icon, TextField, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useEffect, useMemo, useState } from "react";
import { buatKlienKeuanganRekanan, type Gagal, type KlienKeuanganRekanan, type RingkasanRekanan } from "../../lib/keuangan-rekanan/klien.ts";
import { labelPerjanjian, labelPkp } from "../../lib/keuangan-rekanan/model.ts";
import { Halaman, UbinKaca } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DaftarKeuanganRekananProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKeuanganRekanan;
}

const JENIS: Readonly<Record<string, string>> = { clinic: "Klinik", lab: "Lab", outlet: "Outlet", home_visit: "Home visit" };

/**
 * Daftar keuangan rekanan (CR-057 Paket 1, US-1923, US-1926): rekening settlement DOKU Aktif (4 digit terakhir),
 * rekening yang menunggu persetujuan, penanda perjanjian korporat, dan status PKP. Untuk Keuangan (pemasuk) dan
 * Verifikator (pemutus). Otorisasi tetap di API Rust.
 */
export function DaftarKeuanganRekanan({ csrfToken, klien }: DaftarKeuanganRekananProps) {
  const api = useMemo(() => klien ?? buatKlienKeuanganRekanan(csrfToken), [klien, csrfToken]);
  const [item, setItem] = useState<readonly RingkasanRekanan[] | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [cari, setCari] = useState("");

  useEffect(() => {
    void api.daftar().then((h) => {
      if (h.ok) setItem(h.data);
      else setGalat(h);
    });
  }, [api]);

  const tampil = useMemo(() => {
    const q = cari.trim().toLowerCase();
    if (item === null) return null;
    return q === "" ? item : item.filter((r) => `${r.display_name} ${r.legal_name} ${r.city_name}`.toLowerCase().includes(q));
  }, [item, cari]);
  const menunggu = item?.filter((r) => r.has_pending_account).length ?? 0;
  const tanpaRekening = item?.filter((r) => r.active_account_last4 === null || r.active_account_last4 === undefined).length ?? 0;

  return (
    <Halaman
      judul="Keuangan rekanan"
      remah={<span>Keuangan</span>}
      bantu="Rekening settlement DOKU tiap klinik, perjanjian korporat, dan profil pajak. Rekening baru dimasukkan Keuangan dan berlaku setelah disetujui Verifikator lain. Nomor rekening hanya tampil 4 digit terakhir."
      {...(item === null
        ? {}
        : {
            samping: (
              <div className="bo-ubin-baris">
                <UbinKaca label="Menunggu persetujuan">{menunggu}</UbinKaca>
                <UbinKaca label="Tanpa rekening Aktif">{tanpaRekening}</UbinKaca>
              </div>
            ),
          })}
    >
      <div className="bo-filter-baris" role="search">
        <div className="bo-filter">
          <TextField label="Cari nama rekanan atau kota" value={cari} maxLength={100} onChange={(e) => { setCari(e.target.value); }} />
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
          <p>{cari.trim() === "" ? "Belum ada rekanan terdaftar." : "Tidak ada rekanan yang cocok dengan pencarian."}</p>
        </Card>
      ) : tampil === null ? null : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas">
            <caption className="bo-sr">Keuangan rekanan</caption>
            <thead>
              <tr>
                <th scope="col">Rekanan</th>
                <th scope="col" className="rs-kol-lebar">
                  Rekening settlement
                </th>
                <th scope="col">Perjanjian korporat</th>
                <th scope="col" className="rs-kol-lebar">
                  Pajak
                </th>
                <th scope="col">
                  <span className="bo-sr">Aksi</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {tampil.map((r) => {
                const pkp = labelPkp(r.is_pkp);
                const pj = labelPerjanjian(r.agreement_in_effect);
                return (
                  <tr key={r.partner_id}>
                    <th scope="row">
                      <strong>{r.display_name}</strong>
                      <span className="bo-sub">
                        {JENIS[r.partner_type] ?? r.partner_type} · {r.city_name}
                      </span>
                      <RingkasPonsel
                        butir={[
                          {
                            label: "Rekening",
                            penuh: true,
                            nilai:
                              r.active_account_last4 === null || r.active_account_last4 === undefined
                                ? "Belum ada rekening Aktif"
                                : `${r.active_bank_name ?? ""} •••• ${r.active_account_last4}${r.has_pending_account ? " (ada pengajuan menunggu persetujuan)" : ""}`,
                          },
                          { label: "Pajak", nilai: <Badge tone={pkp.tone}>{pkp.label}</Badge> },
                        ]}
                      />
                    </th>
                    <td className="rs-kol-lebar">
                      {r.active_account_last4 === null || r.active_account_last4 === undefined ? (
                        <span className="bo-sub">Belum ada rekening Aktif</span>
                      ) : (
                        <span className="bo-angka">
                          {r.active_bank_name ?? ""} •••• {r.active_account_last4}
                        </span>
                      )}
                      {r.has_pending_account ? (
                        <div className="bo-penanda">
                          <Badge tone="warning">Menunggu persetujuan</Badge>
                        </div>
                      ) : null}
                    </td>
                    <td>
                      <Badge tone={pj.tone}>{pj.label}</Badge>
                    </td>
                    <td className="rs-kol-lebar">
                      <Badge tone={pkp.tone}>{pkp.label}</Badge>
                    </td>
                    <td className="bo-kanan">
                      <Link
                        className="bo-tautan-baris"
                        href={`/rekanan-keuangan/${r.partner_id}`}
                        prefetch={false}
                        aria-label={`Buka keuangan ${r.display_name}`}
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
            <span>Nomor rekening hanya 4 digit terakhir</span>
          </div>
        </div>
      )}
    </Halaman>
  );
}
