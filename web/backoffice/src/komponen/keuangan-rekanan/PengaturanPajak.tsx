"use client";

import { Alert, Badge, Button, Card, TextField, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { buatKlienKeuanganRekanan, type Gagal, type KlienKeuanganRekanan, type PengaturanPajak as Data } from "../../lib/keuangan-rekanan/klien.ts";
import { LABEL_JENIS_BIAYA, LABEL_PERLAKUAN, berlakuMulaiKeIso, type JenisBiaya, type PerlakuanPajak } from "../../lib/keuangan-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { FormProfilPajak } from "./DetailKeuanganRekanan.tsx";
import { TarifPpn } from "./TarifPpn.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface PengaturanPajakProps {
  readonly csrfToken: string;
  /** Hanya untuk test. */
  readonly klien?: KlienKeuanganRekanan;
}

const JENIS: readonly JenisBiaya[] = ["platform_fee", "payment_fee"];

/**
 * Pengaturan pajak Ruang Sehat (CR-057 Paket 1B, US-1926 AC1): profil pajak Ruang Sehat dan perlakuan PPN per jenis
 * biaya, berlaku-mulai segera atau tanggal mendatang (tanpa tanggal lampau), plus tarif PPN PB-21 dengan riwayat dan
 * pembatalan jadwal (US-812 AC4). Tanpa nilai awal: pengaturan yang belum diisi menolak pesanan korporat, tidak pernah 0%
 * diam-diam. Hanya Keuangan.
 */
export function PengaturanPajak({ csrfToken, klien }: PengaturanPajakProps) {
  const api = useMemo(() => klien ?? buatKlienKeuanganRekanan(csrfToken), [klien, csrfToken]);
  const [d, setD] = useState<Data | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);
  const [versi, setVersi] = useState(0);

  const muat = useCallback(async () => {
    const h = await api.pengaturanPajak();
    if (h.ok) {
      setD(h.data);
      setGalat(null);
      setVersi((v) => v + 1);
    } else setGalat(h);
  }, [api]);
  useEffect(() => {
    void muat();
  }, [muat]);
  const selesai = (t: string) => {
    setPesan(t);
    void muat();
  };

  const kini = Date.now();
  const profilKini = d?.platform_tax_profiles.find((p) => Date.parse(p.effective_from) <= kini) ?? null;
  const belumLengkap =
    d !== null &&
    (profilKini === null ||
      d.tax_rate === null ||
      d.tax_rate === undefined ||
      !d.fee_treatments.some((f) => f.fee_kind === "platform_fee" && Date.parse(f.effective_from) <= kini));

  return (
    <Halaman
      judul="Pengaturan pajak"
      remah={<span>Keuangan</span>}
      bantu="Tarif PPN, status PKP Ruang Sehat, dan perlakuan PPN tiap jenis biaya. Perubahan berlaku segera atau pada tanggal mendatang; pesanan yang sudah dikonfirmasi tidak berubah."
    >
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Pengaturan pajak gagal dimuat">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      {d === null ? (
        galat === null ? (
          <Card loading aria-label="Memuat pengaturan pajak" />
        ) : null
      ) : (
        <>
          {belumLengkap ? (
            <Alert variant="warning" title="Pengaturan pajak belum lengkap">
              Pesanan korporat ditolak sampai profil pajak Ruang Sehat, perlakuan PPN biaya platform, dan tarif PPN berlaku semuanya terisi.
            </Alert>
          ) : null}
          <TarifPpn
            api={api}
            berlaku={d.tax_rate ?? null}
            versi={versi}
            onBerubah={(t) => {
              if (t === null) void muat();
              else selesai(t);
            }}
          />
          <section className="bo-bagian" aria-labelledby="judul-profil">
            <h2 id="judul-profil">Profil pajak Ruang Sehat</h2>
            {d.platform_tax_profiles.length === 0 ? (
              <p className="bo-sub">Profil pajak belum diisi.</p>
            ) : (
              <ul className="bo-riwayat">
                {d.platform_tax_profiles.map((p) => {
                  const mendatang = Date.parse(p.effective_from) > kini;
                  return (
                    <li
                      key={p.tax_profile_id}
                      {...(mendatang ? { className: "bo-riwayat--tunggu" } : p === profilKini ? {} : { className: "bo-riwayat--batal" })}
                    >
                      <div>
                        <strong>{p.is_pkp ? `PKP · NPWP •••• ${p.npwp_last4 ?? ""}` : "Bukan PKP"}</strong>{" "}
                        {mendatang ? <Badge tone="info">Mendatang</Badge> : p === profilKini ? <Badge tone="success">Berlaku sekarang</Badge> : null}
                        <span className="bo-sub">
                          {mendatang ? "Mulai" : "Sejak"} {formatWib(p.effective_from)}
                        </span>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
            <FormProfilPajak
              key={profilKini?.tax_profile_id ?? "belum-ada"}
              berlaku={profilKini}
              simpan={(pkp, npwp, b) => api.profilPajakRuangSehat(pkp, npwp, b)}
              onSelesai={selesai}
            />
          </section>
          <section className="bo-bagian" aria-labelledby="judul-biaya">
            <h2 id="judul-biaya">Perlakuan PPN jenis biaya</h2>
            <div className="bo-tabel-bungkus">
              <table className="bo-tabel rs-tabel-ringkas">
                <caption className="bo-sr">Perlakuan PPN jenis biaya</caption>
                <thead>
                  <tr>
                    <th scope="col">Jenis biaya</th>
                    <th scope="col">Berlaku sekarang</th>
                    <th scope="col" className="rs-kol-lebar">
                      Mendatang
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {JENIS.map((j) => {
                    const baris = d.fee_treatments.filter((f) => f.fee_kind === j);
                    const sekarang = baris.find((f) => Date.parse(f.effective_from) <= kini) ?? null;
                    const nanti = baris.filter((f) => Date.parse(f.effective_from) > kini);
                    const mendatang =
                      nanti.length === 0
                        ? "-"
                        : nanti.map((f) => (
                            <span key={f.fee_treatment_id} className="bo-sub">
                              {LABEL_PERLAKUAN[f.tax_treatment]} mulai {formatWib(f.effective_from)}
                            </span>
                          ));
                    return (
                      <tr key={j}>
                        <th scope="row" className="rs-sel-utama">
                          {LABEL_JENIS_BIAYA[j]}
                          <RingkasPonsel butir={[{ label: "Mendatang", nilai: mendatang, penuh: true }]} />
                        </th>
                        <td>
                          {sekarang === null ? (
                            <Badge tone="warning">Belum diisi</Badge>
                          ) : (
                            <>
                              <Badge tone={sekarang.tax_treatment === "taxable" ? "info" : "neutral"}>{LABEL_PERLAKUAN[sekarang.tax_treatment]}</Badge>
                              <span className="bo-sub">sejak {formatWib(sekarang.effective_from)}</span>
                            </>
                          )}
                        </td>
                        <td className="rs-kol-lebar">{mendatang}</td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
            <FormPerlakuanBiaya api={api} onSelesai={selesai} />
          </section>
        </>
      )}
    </Halaman>
  );
}

function FormPerlakuanBiaya({ api, onSelesai }: { readonly api: KlienKeuanganRekanan; readonly onSelesai: (t: string) => void }) {
  const idJenis = useId();
  const idPerlakuan = useId();
  const [jenis, setJenis] = useState<JenisBiaya>("platform_fee");
  const [perlakuan, setPerlakuan] = useState<PerlakuanPajak>("taxable");
  const [mulai, setMulai] = useState("");
  const [gi, setGi] = useState<string | undefined>(undefined);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const kirim = async () => {
    const iso = berlakuMulaiKeIso(mulai);
    if (iso === undefined) {
      setGi("Tanggal mulai berlaku tidak valid.");
      return;
    }
    setGi(undefined);
    setSibuk(true);
    const h = await api.perlakuanBiaya(jenis, perlakuan, iso);
    setSibuk(false);
    if (!h.ok) {
      setGi(h.isian.find((e) => e.field === "effective_from")?.message);
      setGalat(h);
      return;
    }
    setGalat(null);
    setMulai("");
    onSelesai(`Perlakuan PPN ${LABEL_JENIS_BIAYA[jenis].toLowerCase()} tersimpan.`);
  };
  return (
    <form
      className="bo-form bo-form-sempit"
      noValidate
      onSubmit={(e) => {
        e.preventDefault();
        void kirim();
      }}
    >
      {galat === null ? null : (
        <Alert variant="danger" title="Perlakuan belum tersimpan">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <div className="bo-grid-2">
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idJenis}>
            Jenis biaya
          </label>
          <select
            id={idJenis}
            className="rs-field__input"
            value={jenis}
            onChange={(e) => {
              setJenis(e.target.value === "payment_fee" ? "payment_fee" : "platform_fee");
            }}
          >
            {JENIS.map((j) => (
              <option key={j} value={j}>
                {LABEL_JENIS_BIAYA[j]}
              </option>
            ))}
          </select>
        </div>
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idPerlakuan}>
            Perlakuan PPN
          </label>
          <select
            id={idPerlakuan}
            className="rs-field__input"
            value={perlakuan}
            onChange={(e) => {
              setPerlakuan(e.target.value === "exempt" ? "exempt" : "taxable");
            }}
          >
            <option value="taxable">{LABEL_PERLAKUAN.taxable}</option>
            <option value="exempt">{LABEL_PERLAKUAN.exempt}</option>
          </select>
        </div>
      </div>
      <TextField
        label="Berlaku mulai (opsional)"
        type="datetime-local"
        value={mulai}
        onChange={(e) => {
          setMulai(e.target.value);
        }}
        hint="Kosongkan untuk berlaku segera. Tanggal lampau tidak diterima. Waktu dalam WIB."
        {...(gi === undefined ? {} : { error: gi })}
      />
      <div className="bo-tombol-baris">
        <Button type="submit" variant="secondary" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan perlakuan PPN
        </Button>
      </div>
    </form>
  );
}
