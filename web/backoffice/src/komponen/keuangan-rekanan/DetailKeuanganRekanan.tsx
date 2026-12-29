"use client";

import { RC } from "@rs/api-client";
import { Alert, Badge, Button, Card, Checkbox, FileInput, Icon, TextField, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import {
  buatKlienKeuanganRekanan,
  type BarisBiayaRekanan,
  type BarisMargin,
  type Gagal,
  type KeuanganRekanan,
  type JenisMargin,
  type KlienKeuanganRekanan,
  type Rekening,
} from "../../lib/keuangan-rekanan/klien.ts";
import {
  ALASAN_TOLAK_REKENING,
  LABEL_STATUS_REKENING,
  JENIS_BIAYA_REKANAN,
  berlakuMulaiKeIso,
  bolehBiayaRekanan,
  hanyaAngka,
  idSettlementSah,
  labelAlasanTolak,
  labelBiayaRekanan,
  labelMargin,
  labelPerjanjian,
  labelPkp,
  namaSama,
  nominalRupiah,
  nomorRekeningSah,
  npwpSah,
  persenMarginKeBp,
  teksPersen,
  type AlasanTolakRekening,
  type JenisBiayaRekanan,
} from "../../lib/keuangan-rekanan/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PilihAlasan } from "../mutasi/bersama.tsx";
import { RiwayatJadwal, type BarisJadwal } from "./RiwayatJadwal.tsx";
import { useAntrean } from "../PenyediaAntrean.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface DetailKeuanganRekananProps {
  readonly csrfToken: string;
  readonly partnerId: string;
  /** Hanya untuk test (bawaan: dari profil sesi). */
  readonly subPeran?: readonly string[];
  /** Hanya untuk test. */
  readonly klien?: KlienKeuanganRekanan;
}

const JENIS_DOKUMEN = "application/pdf,image/jpeg,image/png";

const jadwalMargin = (m: BarisMargin): BarisJadwal => ({ id: m.margin_rule_id, label: labelMargin(m), mulai: m.effective_from, state: m.state });
const jadwalBiaya = (b: BarisBiayaRekanan): BarisJadwal => ({
  id: b.partner_fee_rule_id,
  label: labelBiayaRekanan(b),
  mulai: b.effective_from,
  state: b.state,
});

/** Baris berlaku sekarang = terbaru yang sudah mulai; sisanya mendatang (deret berlaku-mulai, urut terbaru dulu). */
function berlakuSekarang<T extends { readonly effective_from: string }>(baris: readonly T[], kini: number): { kini: T | null; mendatang: readonly T[] } {
  const mendatang = baris.filter((b) => Date.parse(b.effective_from) > kini);
  const kiniBaris = baris.find((b) => Date.parse(b.effective_from) <= kini) ?? null;
  return { kini: kiniBaris, mendatang };
}

/** Galat isian dari server dipetakan ke kunci formulir yang dikenal; `alias` memetakan field server lain ke satu kunci. */
function petakanIsian<K extends string>(
  isian: readonly { readonly field: string; readonly message: string }[],
  kunci: readonly K[],
  alias: Readonly<Record<string, K>> = {},
): Partial<Record<K, string>> {
  const out: Partial<Record<K, string>> = {};
  for (const e of isian) {
    const k = (kunci as readonly string[]).includes(e.field) ? (e.field as K) : alias[e.field];
    if (k !== undefined) out[k] ??= e.message;
  }
  return out;
}

function GalatAlert({ galat, judul }: { readonly galat: Gagal | null; readonly judul: string }) {
  return galat === null ? null : (
    <Alert variant="danger" title={judul}>
      <PesanGalat galat={galat} />
    </Alert>
  );
}

/** Isian "Berlaku mulai" (kosong = segera; WIB). */
function BerlakuMulai({ nilai, onUbah, galat }: { readonly nilai: string; readonly onUbah: (v: string) => void; readonly galat?: string | undefined }) {
  return (
    <TextField
      label="Berlaku mulai (opsional)"
      type="datetime-local"
      value={nilai}
      onChange={(e) => { onUbah(e.target.value); }}
      hint="Kosongkan untuk berlaku segera. Tanggal lampau tidak diterima. Waktu dalam WIB."
      {...(galat === undefined ? {} : { error: galat })}
    />
  );
}

/**
 * Keuangan satu rekanan (CR-057 Paket 1): rekening settlement DOKU (US-1923, KEPUTUSAN-1641), perjanjian korporat, dan
 * profil pajak klinik (US-1926 AC1), margin (US-809), dan biaya rekanan klinik/lab (US-810 AC1). Keuangan memasukkan rekening, menandai perjanjian, dan mengisi profil pajak;
 * Verifikator lain memutuskan rekening setelah mencocokkan status Verified di DOKU, 4 digit terakhir, dan nama pemilik.
 * Nomor rekening lengkap tidak pernah dikirim ke browser; NPWP hanya 4 digit terakhir. Otorisasi di API Rust.
 */
export function DetailKeuanganRekanan({ csrfToken, partnerId, subPeran, klien }: DetailKeuanganRekananProps) {
  const api = useMemo(() => klien ?? buatKlienKeuanganRekanan(csrfToken), [klien, csrfToken]);
  const antrean = useAntrean();
  const peran = subPeran ?? antrean.subPeran;
  const keuangan = peran.includes("Keuangan");
  const verifikator = peran.includes("Verifikator");
  const [d, setD] = useState<KeuanganRekanan | null>(null);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);
  /** Naik setiap data rekanan dimuat ulang: riwayat margin dan biaya rekanan kembali ke halaman pertama. */
  const [versi, setVersi] = useState(0);

  const muat = useCallback(async () => {
    const h = await api.detail(partnerId);
    if (h.ok) {
      setD(h.data);
      setGalat(null);
      setVersi((v) => v + 1);
    } else setGalat(h);
  }, [api, partnerId]);

  const riwayatMargin = useCallback(
    async (cursor: string | null) => {
      const h = await api.riwayatMargin(partnerId, cursor);
      return h.ok ? { ok: true as const, data: { ...h.data, items: h.data.items.map(jadwalMargin) } } : h;
    },
    [api, partnerId],
  );
  const riwayatBiaya = useCallback(
    async (cursor: string | null) => {
      const h = await api.riwayatBiayaRekanan(partnerId, cursor);
      return h.ok ? { ok: true as const, data: { ...h.data, items: h.data.items.map(jadwalBiaya) } } : h;
    },
    [api, partnerId],
  );
  const berubah = (teks: string | null) => {
    setPesan(teks);
    void muat();
  };

  useEffect(() => {
    void muat();
  }, [muat]);

  const selesai = (teks: string) => {
    setPesan(teks);
    void muat();
  };

  const remah = (
    <>
      <Link href="/rekanan-keuangan" prefetch={false}>
        Keuangan rekanan
      </Link>
      <Icon name="chevron_right" size={16} />
      <span>{d?.display_name ?? "Rekanan"}</span>
    </>
  );

  if (d === null) {
    return (
      <Halaman judul="Keuangan rekanan" remah={remah}>
        {galat === null ? <Card loading aria-label="Memuat keuangan rekanan" /> : <GalatAlert galat={galat} judul="Data rekanan gagal dimuat" />}
      </Halaman>
    );
  }

  const kini = Date.now();
  const pajak = berlakuSekarang(d.tax_profiles, kini);
  const perjanjian = berlakuSekarang(d.corporate_agreements, kini);
  const pkp = labelPkp(pajak.kini?.is_pkp);
  const pj = labelPerjanjian(perjanjian.kini?.in_effect);
  const menunggu = d.settlement_accounts.find((a) => a.status === "pending_approval") ?? null;

  return (
    <Halaman
      judul={d.display_name}
      remah={remah}
      sub={
        <div className="bo-penanda">
          <Badge tone={pkp.tone}>{pkp.label}</Badge>
          <Badge tone={pj.tone}>{pj.label}</Badge>
        </div>
      }
      bantu={`Nama badan: ${d.legal_name}. Nama ini menjadi acuan nama pemilik rekening dan penerbit invoice korporat.`}
    >
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      <GalatAlert galat={galat} judul="Data rekanan gagal dimuat ulang" />

      <section className="bo-bagian" aria-labelledby="judul-rekening">
        <h2 id="judul-rekening">Rekening settlement DOKU</h2>
        <p className="bo-bantu">
          Dana bagian klinik dari pembayaran korporat dipindahkan DOKU ke rekening Aktif. Satu klinik hanya punya satu rekening Aktif; rekening baru
          menggantikan yang lama setelah disetujui.
        </p>
        {d.settlement_accounts.length === 0 ? (
          <Card>
            <p>Belum ada rekening settlement. Pembayaran korporat ke klinik ini belum dapat diteruskan.</p>
          </Card>
        ) : (
          <div className="bo-tabel-bungkus">
            <table className="bo-tabel rs-tabel-ringkas">
              <caption className="bo-sr">Rekening settlement</caption>
              <thead>
                <tr>
                  <th scope="col">Rekening</th>
                  <th scope="col" className="rs-kol-lebar">
                    ID settlement
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Dimasukkan
                  </th>
                  <th scope="col" className="rs-kol-lebar">
                    Keputusan
                  </th>
                  <th scope="col">Status</th>
                </tr>
              </thead>
              <tbody>
                {d.settlement_accounts.map((a) => (
                  <BarisRekening key={a.settlement_account_id} a={a} />
                ))}
              </tbody>
            </table>
          </div>
        )}
        {menunggu !== null && verifikator && !menunggu.entered_by_me ? (
          <PutuskanRekening a={menunggu} namaBadan={d.legal_name} api={api} onSelesai={selesai} />
        ) : null}
        {menunggu !== null && verifikator && menunggu.entered_by_me ? (
          <Alert variant="info" title="Rekening ini Anda masukkan sendiri">
            Keputusan harus diambil Verifikator lain (pemisahan tugas).
          </Alert>
        ) : null}
        {keuangan && menunggu === null ? <FormRekening partnerId={d.partner_id} namaBadan={d.legal_name} api={api} onSelesai={selesai} /> : null}
        {keuangan && menunggu !== null ? (
          <Alert variant="info" title="Menunggu persetujuan Verifikator">
            Rekening baru dapat dimasukkan setelah rekening yang menunggu diputuskan.
          </Alert>
        ) : null}
      </section>

      <section className="bo-bagian" aria-labelledby="judul-perjanjian">
        <h2 id="judul-perjanjian">Perjanjian korporat</h2>
        <p className="bo-bantu">
          Tandai berlaku setelah perjanjian korporat dengan klinik ini ditandatangani. Pembayaran pesanan korporat ke klinik tanpa perjanjian berlaku
          akan ditahan.
        </p>
        <Riwayat
          baris={d.corporate_agreements.map((p) => ({
            id: p.corporate_agreement_id,
            label: p.in_effect ? "Berlaku" : "Tidak berlaku",
            mulai: p.effective_from,
          }))}
          kini={kini}
          kosong="Belum pernah ditandai."
        />
        {keuangan ? <FormPerjanjian partnerId={d.partner_id} api={api} onSelesai={selesai} /> : null}
      </section>

      <section className="bo-bagian" aria-labelledby="judul-margin">
        <h2 id="judul-margin">Margin</h2>
        <p className="bo-bantu">
          Harga untuk pasien dan perusahaan = harga rekanan + margin. Perubahan berlaku sejak waktu yang dipilih; pesanan yang harganya sudah terkunci tetap
          memakai margin lama. Riwayat perubahan tetap tersimpan.
        </p>
        {d.current_margin_rule !== null && d.current_margin_rule !== undefined ? null : (
          <Alert variant="info" title="Belum ada margin khusus yang berlaku">
            {d.default_margin_percent_bp === null || d.default_margin_percent_bp === undefined
              ? "Margin default belum diatur, jadi layanan rekanan ini belum dapat ditampilkan."
              : `Rekanan ini memakai margin default ${teksPersen(d.default_margin_percent_bp)} dari harga rekanan sampai margin khusus diatur.`}
          </Alert>
        )}
        <RiwayatJadwal
          benda="margin"
          judulRiwayat="Riwayat margin"
          kosong="Belum ada riwayat margin khusus."
          muatHalaman={riwayatMargin}
          batalkan={keuangan ? (id, alasan) => api.batalkanMargin(d.partner_id, id, alasan) : null}
          versi={versi}
          onBerubah={berubah}
        />
        {keuangan ? <FormMargin partnerId={d.partner_id} api={api} onSelesai={selesai} /> : null}
      </section>

      {bolehBiayaRekanan(d.partner_type) ? (
        <section className="bo-bagian" aria-labelledby="judul-biaya-rekanan">
          <h2 id="judul-biaya-rekanan">Biaya rekanan</h2>
          <p className="bo-bantu">
            Biaya yang dikenakan Ruang Sehat kepada klinik atau lab ini: langganan per bulan atau per pendaftaran. Perubahan berlaku sejak waktu yang
            dipilih; riwayat perubahan tetap tersimpan. Tagihan bulanan belum dihitung otomatis sampai cara penagihan diputuskan.
          </p>
          {d.current_partner_fee_rule !== null && d.current_partner_fee_rule !== undefined ? null : (
            <Alert variant="info" title="Belum ada biaya rekanan yang berlaku">
              Biaya rekanan untuk rekanan ini belum diatur. Pilih "Tidak ada biaya rekanan" bila memang tidak dikenakan.
            </Alert>
          )}
          <RiwayatJadwal
            benda="biaya rekanan"
            judulRiwayat="Riwayat biaya rekanan"
            kosong="Belum ada riwayat biaya rekanan."
            muatHalaman={riwayatBiaya}
            batalkan={keuangan ? (id, alasan) => api.batalkanBiayaRekanan(d.partner_id, id, alasan) : null}
            versi={versi}
            onBerubah={berubah}
          />
          {keuangan ? <FormBiayaRekanan partnerId={d.partner_id} api={api} onSelesai={selesai} /> : null}
        </section>
      ) : null}

      <section className="bo-bagian" aria-labelledby="judul-pajak">
        <h2 id="judul-pajak">Profil pajak klinik</h2>
        <p className="bo-bantu">
          Status Pengusaha Kena Pajak (PKP) menentukan apakah PPN bagian klinik dipungut di pesanan korporat. Tanpa profil pajak berlaku, pesanan korporat
          ke klinik ini ditolak.
        </p>
        <Riwayat
          baris={d.tax_profiles.map((p) => ({
            id: p.tax_profile_id,
            label: p.is_pkp ? `PKP · NPWP •••• ${p.npwp_last4 ?? ""}` : "Bukan PKP",
            mulai: p.effective_from,
          }))}
          kini={kini}
          kosong="Profil pajak belum diisi."
        />
        {keuangan ? (
          <FormProfilPajak
            key={pajak.kini?.tax_profile_id ?? "belum-ada"}
            berlaku={pajak.kini}
            simpan={(pkpBaru, npwp, b) => api.profilPajakKlinik(d.partner_id, pkpBaru, npwp, b)}
            onSelesai={selesai}
          />
        ) : null}
      </section>
    </Halaman>
  );
}

function BarisRekening({ a }: { readonly a: Rekening }) {
  const s = LABEL_STATUS_REKENING[a.status];
  const alasan = labelAlasanTolak(a.reason_code);
  const beda = a.holder_mismatch_reason ?? null;
  const keputusan =
    a.decided_at === null || a.decided_at === undefined
      ? "Belum diputuskan"
      : [formatWib(a.decided_at), alasan === null ? null : `Alasan: ${alasan}`, beda === null ? null : `Nama berbeda: ${beda}`]
          .filter((x) => x !== null)
          .join(" · ");
  return (
    <tr>
      <th scope="row" className="rs-sel-utama">
        <strong>
          {a.bank_name} •••• {a.account_last4}
        </strong>
        <span className="bo-sub">a.n. {a.account_holder_name}</span>
        <RingkasPonsel
          butir={[
            { label: "ID settlement", nilai: <span className="bo-angka">{a.settlement_id ?? "-"}</span>, penuh: true },
            { label: "Dimasukkan", nilai: `${formatWib(a.entered_at)}${a.entered_by_me ? " oleh Anda" : ""}`, penuh: true },
            { label: "Keputusan", nilai: keputusan, penuh: true },
          ]}
        />
      </th>
      <td className="bo-angka rs-kol-lebar">{a.settlement_id ?? "-"}</td>
      <td className="rs-kol-lebar">
        {formatWib(a.entered_at)}
        {a.entered_by_me ? <span className="bo-sub">oleh Anda</span> : null}
      </td>
      <td className="rs-kol-lebar">
        {a.decided_at === null || a.decided_at === undefined ? (
          <span className="bo-sub">Belum diputuskan</span>
        ) : (
          <>
            {formatWib(a.decided_at)}
            {alasan === null ? null : <span className="bo-sub">Alasan: {alasan}</span>}
            {beda === null ? null : <span className="bo-sub">Nama berbeda: {beda}</span>}
          </>
        )}
      </td>
      <td className="rs-sel-status">
        <Badge tone={s.tone}>{s.label}</Badge>
      </td>
    </tr>
  );
}

function Riwayat({
  baris,
  kini,
  kosong,
}: {
  readonly baris: readonly { readonly id: string; readonly label: string; readonly mulai: string }[];
  readonly kini: number;
  readonly kosong: string;
}) {
  if (baris.length === 0) return <p className="bo-sub">{kosong}</p>;
  const kiniId = baris.find((b) => Date.parse(b.mulai) <= kini)?.id;
  return (
    <ul className="bo-riwayat">
      {baris.map((b) => {
        const mendatang = Date.parse(b.mulai) > kini;
        const kelas = mendatang ? "bo-riwayat--tunggu" : b.id === kiniId ? null : "bo-riwayat--batal";
        return (
          <li key={b.id} {...(kelas === null ? {} : { className: kelas })}>
            <div>
              <strong>{b.label}</strong>{" "}
              {mendatang ? <Badge tone="info">Mendatang</Badge> : b.id === kiniId ? <Badge tone="success">Berlaku sekarang</Badge> : null}
              <span className="bo-sub">
                {mendatang ? "Mulai" : "Sejak"} {formatWib(b.mulai)}
              </span>
            </div>
          </li>
        );
      })}
    </ul>
  );
}

type IsianRekening = "bank_name" | "account_holder_name" | "account_number" | "settlement_id" | "dokumen";
const ISIAN_REKENING: readonly IsianRekening[] = ["bank_name", "account_holder_name", "account_number", "settlement_id", "dokumen"];
type IsianKeputusan = "gateway_verified_checked" | "holder_mismatch_reason" | "reason_code";
const ISIAN_KEPUTUSAN: readonly IsianKeputusan[] = ["gateway_verified_checked", "holder_mismatch_reason", "reason_code"];
type IsianPajak = "npwp" | "effective_from";

function FormRekening({
  partnerId,
  namaBadan,
  api,
  onSelesai,
}: {
  readonly partnerId: string;
  readonly namaBadan: string;
  readonly api: KlienKeuanganRekanan;
  readonly onSelesai: (t: string) => void;
}) {
  const idDok = useId();
  const [buka, setBuka] = useState(false);
  const [bank, setBank] = useState("");
  const [pemilik, setPemilik] = useState(namaBadan);
  const [nomor, setNomor] = useState("");
  const [sid, setSid] = useState("");
  const [dok, setDok] = useState<File | null>(null);
  const [gi, setGi] = useState<Partial<Record<IsianRekening, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  if (!buka) {
    return (
      <div className="bo-tombol-baris">
        <Button onClick={() => { setBuka(true); }}>
          <Icon name="add" size={18} />
          Masukkan rekening settlement
        </Button>
      </div>
    );
  }

  const kirim = async () => {
    if (sibuk) return;
    const g: Partial<Record<IsianRekening, string>> = {};
    if (bank.trim() === "") g.bank_name = "Isi nama bank.";
    if (pemilik.trim() === "") g.account_holder_name = "Isi nama pemilik rekening seperti di buku tabungan atau DOKU.";
    if (!nomorRekeningSah(nomor)) g.account_number = "Nomor rekening harus 5 sampai 34 angka.";
    if (!idSettlementSah(sid)) g.settlement_id = "Isi ID settlement dari DOKU Back Office (huruf, angka, atau _ . : -).";
    if (dok === null) g.dokumen = "Pilih dokumen kepemilikan rekening (PDF, JPG, atau PNG).";
    setGi(g);
    setGalat(null);
    if (Object.keys(g).length > 0 || dok === null) return;
    setSibuk(true);
    const h = await api.masukkanRekening(
      partnerId,
      { bank_name: bank.trim(), account_holder_name: pemilik.trim(), account_number: nomor.replace(/[\s-]/g, ""), settlement_id: sid.trim() },
      dok,
    );
    setSibuk(false);
    if (!h.ok) {
      const s = petakanIsian(h.isian, ISIAN_REKENING, { upload_slot_id: "dokumen", content_type: "dokumen", size_bytes: "dokumen" });
      // 3158 cukup ditandai di isiannya (tanpa alert yang mengulang pesan yang sama).
      const dipakai = h.kode === RC.idSettlementDipakai;
      if (dipakai) s.settlement_id = "ID settlement ini sudah dipakai rekening Aktif klinik lain.";
      setGi(s);
      setGalat(dipakai ? null : h);
      return;
    }
    setNomor("");
    setBuka(false);
    onSelesai("Rekening tersimpan dan menunggu persetujuan Verifikator.");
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
      <h3>Rekening settlement baru</h3>
      <GalatAlert galat={galat} judul="Rekening belum tersimpan" />
      <Alert variant="info" title="Perlu persetujuan Verifikator">
        Daftarkan rekening di DOKU dulu, lalu salin ID settlement-nya ke sini. Rekening baru berlaku setelah Verifikator lain mencocokkan status Verified
        di DOKU.
      </Alert>
      <div className="bo-grid-2">
        <TextField label="Nama bank" value={bank} maxLength={100} onChange={(e) => { setBank(e.target.value); }} {...(gi.bank_name === undefined ? {} : { error: gi.bank_name })} />
        <TextField
          label="Nomor rekening"
          inputMode="numeric"
          autoComplete="off"
          value={nomor}
          maxLength={40}
          onChange={(e) => { setNomor(e.target.value); }}
          hint="Disimpan terenkripsi; setelah tersimpan hanya 4 digit terakhir yang tampil."
          {...(gi.account_number === undefined ? {} : { error: gi.account_number })}
        />
      </div>
      <TextField
        label="Nama pemilik rekening"
        value={pemilik}
        maxLength={200}
        onChange={(e) => { setPemilik(e.target.value); }}
        hint={namaSama(pemilik, namaBadan) ? "Sama dengan nama badan klinik." : "Berbeda dari nama badan klinik: Verifikator wajib menulis alasan saat menyetujui."}
        {...(gi.account_holder_name === undefined ? {} : { error: gi.account_holder_name })}
      />
      <TextField
        label="ID settlement DOKU"
        value={sid}
        maxLength={64}
        onChange={(e) => { setSid(e.target.value); }}
        hint="Dari menu rekening settlement di DOKU Back Office."
        {...(gi.settlement_id === undefined ? {} : { error: gi.settlement_id })}
      />
      <div className="rs-field">
        <label className="rs-field__label" htmlFor={idDok}>
          Dokumen kepemilikan rekening
        </label>
        <FileInput
          id={idDok}
          file={dok}
          accept={JENIS_DOKUMEN}
          invalid={gi.dokumen !== undefined}
          aria-describedby={`${idDok}-hint${gi.dokumen === undefined ? "" : ` ${idDok}-galat`}`}
          onFileChange={setDok}
        />
        <p className="rs-field__hint" id={`${idDok}-hint`}>
          Misalnya halaman depan buku tabungan atau surat keterangan bank. PDF, JPG, atau PNG. Hanya Keuangan dan Verifikator yang dapat membuka.
        </p>
        {gi.dokumen === undefined ? null : (
          <p className="rs-field__error" id={`${idDok}-galat`}>
            <span aria-hidden="true" className="rs-field__error-icon">
              !
            </span>
            <span>{gi.dokumen}</span>
          </p>
        )}
      </div>
      <div className="bo-tombol-baris">
        <Button variant="secondary" type="button" onClick={() => { setBuka(false); }}>
          Batal
        </Button>
        <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan dan kirim untuk persetujuan
        </Button>
      </div>
    </form>
  );
}

function PutuskanRekening({
  a,
  namaBadan,
  api,
  onSelesai,
}: {
  readonly a: Rekening;
  readonly namaBadan: string;
  readonly api: KlienKeuanganRekanan;
  readonly onSelesai: (t: string) => void;
}) {
  const idAlasan = useId();
  const berbeda = !namaSama(a.account_holder_name, namaBadan);
  const [cek, setCek] = useState(false);
  const [alasanNama, setAlasanNama] = useState("");
  const [alasanTolak, setAlasanTolak] = useState<AlasanTolakRekening | "">("");
  const [mode, setMode] = useState<"setuju" | "tolak" | null>(null);
  const [gi, setGi] = useState<Partial<Record<IsianKeputusan, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const [galatDok, setGalatDok] = useState<Gagal | null>(null);

  const bukaDokumen = async () => {
    const h = await api.bukaDokumen(a.settlement_account_id);
    if (h.ok) window.open(h.data.url, "_blank", "noopener,noreferrer");
    else setGalatDok(h);
  };

  const kirim = async (setuju: boolean) => {
    if (sibuk) return;
    const g: Partial<Record<IsianKeputusan, string>> = {};
    if (setuju && !cek) g.gateway_verified_checked = "Pastikan status rekening Verified di DOKU sebelum menyetujui.";
    if (setuju && berbeda && alasanNama.trim() === "") g.holder_mismatch_reason = "Tulis alasan menyetujui rekening atas nama lain.";
    if (!setuju && alasanTolak === "") g.reason_code = "Pilih alasan penolakan.";
    setGi(g);
    setGalat(null);
    setMode(setuju ? "setuju" : "tolak");
    if (Object.keys(g).length > 0) return;
    setSibuk(true);
    const h = await api.putuskan(
      a.settlement_account_id,
      setuju
        ? { setuju: true, diverifikasiDoku: cek, alasanNamaBerbeda: alasanNama.trim() === "" ? null : alasanNama.trim() }
        : { setuju: false, alasan: alasanTolak === "" ? null : alasanTolak },
    );
    setSibuk(false);
    if (!h.ok) {
      setGi(petakanIsian(h.isian, ISIAN_KEPUTUSAN));
      setGalat(h);
      return;
    }
    onSelesai(setuju ? "Rekening disetujui dan menjadi rekening Aktif." : "Rekening ditolak.");
  };

  return (
    <Card>
      <h3>Putuskan rekening {a.bank_name} •••• {a.account_last4}</h3>
      <GalatAlert galat={galat} judul={galat?.kode === RC.rekeningSettlementPemasukMemutuskan ? "Tidak dapat memutuskan rekening sendiri" : "Keputusan belum tersimpan"} />
      <dl className="bo-dl">
        <dt>Nama pemilik</dt>
        <dd>{a.account_holder_name}</dd>
        <dt>Nama badan klinik</dt>
        <dd>{namaBadan}</dd>
        <dt>ID settlement DOKU</dt>
        <dd className="bo-angka">{a.settlement_id ?? "-"}</dd>
        <dt>Dimasukkan</dt>
        <dd>{formatWib(a.entered_at)}</dd>
      </dl>
      {berbeda ? (
        <Alert variant="warning" title="Nama pemilik berbeda dari nama badan klinik">
          Setujui hanya bila ada dasar yang jelas, lalu tulis alasannya.
        </Alert>
      ) : null}
      <div className="bo-tombol-baris">
        <Button variant="secondary" type="button" onClick={() => void bukaDokumen()}>
          <Icon name="description" size={18} />
          Buka dokumen kepemilikan
        </Button>
      </div>
      <GalatAlert galat={galatDok} judul="Dokumen gagal dibuka" />
      <Checkbox
        label={`Saya sudah memastikan di DOKU Back Office: status rekening Verified, 4 digit terakhir ${a.account_last4}, dan nama pemilik cocok.`}
        checked={cek}
        onChange={(e) => { setCek(e.target.checked); }}
        {...(mode === "setuju" && gi.gateway_verified_checked !== undefined ? { error: gi.gateway_verified_checked } : {})}
      />
      {berbeda ? (
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idAlasan}>
            Alasan menyetujui nama pemilik yang berbeda
          </label>
          <textarea
            id={idAlasan}
            className="rs-field__input"
            maxLength={500}
            rows={3}
            value={alasanNama}
            aria-invalid={gi.holder_mismatch_reason === undefined ? undefined : true}
            {...(gi.holder_mismatch_reason === undefined ? {} : { "aria-describedby": `${idAlasan}-galat` })}
            onChange={(e) => { setAlasanNama(e.target.value); }}
          />
          {gi.holder_mismatch_reason === undefined ? null : (
            <p className="rs-field__error" id={`${idAlasan}-galat`}>
              <span aria-hidden="true" className="rs-field__error-icon">
                !
              </span>
              <span>{gi.holder_mismatch_reason}</span>
            </p>
          )}
        </div>
      ) : null}
      <div className="bo-tombol-baris">
        <Button type="button" loading={sibuk && mode === "setuju"} loadingLabel="Menyimpan..." onClick={() => void kirim(true)}>
          Setujui rekening
        </Button>
      </div>
      <PilihAlasan
        label="Alasan penolakan"
        nilai={alasanTolak}
        pilihan={ALASAN_TOLAK_REKENING}
        galat={mode === "tolak" ? (gi.reason_code ?? null) : null}
        onUbah={setAlasanTolak}
      />
      <div className="bo-tombol-baris">
        <Button variant="secondary" type="button" loading={sibuk && mode === "tolak"} loadingLabel="Menyimpan..." onClick={() => void kirim(false)}>
          Tolak rekening
        </Button>
      </div>
    </Card>
  );
}

function FormPerjanjian({ partnerId, api, onSelesai }: { readonly partnerId: string; readonly api: KlienKeuanganRekanan; readonly onSelesai: (t: string) => void }) {
  const idPilih = useId();
  const [berlaku, setBerlaku] = useState<"ya" | "tidak">("ya");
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
    const h = await api.tandaiPerjanjian(partnerId, berlaku === "ya", iso);
    setSibuk(false);
    if (!h.ok) {
      setGi(h.isian.find((e) => e.field === "effective_from")?.message);
      setGalat(h);
      return;
    }
    setGalat(null);
    setMulai("");
    onSelesai(berlaku === "ya" ? "Perjanjian korporat ditandai berlaku." : "Perjanjian korporat ditandai tidak berlaku.");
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
      <GalatAlert galat={galat} judul="Penanda belum tersimpan" />
      <div className="bo-grid-2">
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idPilih}>
            Status perjanjian
          </label>
          <select id={idPilih} className="rs-field__input" value={berlaku} onChange={(e) => { setBerlaku(e.target.value === "tidak" ? "tidak" : "ya"); }}>
            <option value="ya">Berlaku</option>
            <option value="tidak">Tidak berlaku</option>
          </select>
        </div>
        <BerlakuMulai nilai={mulai} onUbah={setMulai} galat={gi} />
      </div>
      <div className="bo-tombol-baris">
        <Button type="submit" variant="secondary" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan penanda perjanjian
        </Button>
      </div>
    </form>
  );
}

/** Formulir margin rekanan (US-809 AC1): jenis persen atau nominal, nilai, berlaku mulai. Hanya untuk Keuangan. */
function FormMargin({ partnerId, api, onSelesai }: { readonly partnerId: string; readonly api: KlienKeuanganRekanan; readonly onSelesai: (t: string) => void }) {
  const idJenis = useId();
  const [jenis, setJenis] = useState<JenisMargin>("percent");
  const [nilai, setNilai] = useState("");
  const [mulai, setMulai] = useState("");
  const [gNilai, setGNilai] = useState<string | undefined>(undefined);
  const [gMulai, setGMulai] = useState<string | undefined>(undefined);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const kirim = async () => {
    const angka = jenis === "percent" ? persenMarginKeBp(nilai) : nominalRupiah(nilai);
    const iso = berlakuMulaiKeIso(mulai);
    setGNilai(
      angka === null
        ? jenis === "percent"
          ? "Isi persen 0 sampai 100, paling banyak dua angka di belakang koma."
          : "Isi nominal Rupiah tanpa desimal, Rp0 atau lebih."
        : undefined,
    );
    setGMulai(iso === undefined ? "Tanggal mulai berlaku tidak valid." : undefined);
    if (angka === null || iso === undefined) return;
    setSibuk(true);
    const h = await api.aturMargin(partnerId, jenis, angka, iso);
    setSibuk(false);
    if (!h.ok) {
      setGNilai(h.isian.find((e) => e.field === "percent_bp" || e.field === "fixed_idr")?.message);
      setGMulai(h.isian.find((e) => e.field === "effective_from")?.message);
      setGalat(h);
      return;
    }
    setGalat(null);
    setNilai("");
    setMulai("");
    onSelesai(iso === null ? "Margin baru berlaku sekarang." : "Margin baru tersimpan dan berlaku pada waktu yang dipilih.");
  };
  return (
    <form
      className="bo-form bo-form-sempit"
      noValidate
      aria-label="Atur margin"
      onSubmit={(e) => {
        e.preventDefault();
        void kirim();
      }}
    >
      <GalatAlert galat={galat} judul="Margin belum tersimpan" />
      <div className="bo-grid-2">
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idJenis}>
            Jenis margin
          </label>
          <select
            id={idJenis}
            className="rs-field__input"
            value={jenis}
            onChange={(e) => {
              setJenis(e.target.value === "fixed" ? "fixed" : "percent");
              setGNilai(undefined);
            }}
          >
            <option value="percent">Persen dari harga rekanan</option>
            <option value="fixed">Nominal Rupiah per peserta</option>
          </select>
        </div>
        <TextField
          label={jenis === "percent" ? "Margin (%)" : "Margin (Rp)"}
          inputMode="decimal"
          autoComplete="off"
          value={nilai}
          onChange={(e) => {
            setNilai(e.target.value);
            setGNilai(undefined);
          }}
          hint={jenis === "percent" ? "Contoh 15 atau 12,5. Boleh 0." : "Contoh 25000. Boleh 0."}
          {...(gNilai === undefined ? {} : { error: gNilai })}
        />
      </div>
      <BerlakuMulai nilai={mulai} onUbah={setMulai} galat={gMulai} />
      <div className="bo-tombol-baris">
        <Button type="submit" variant="secondary" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan margin
        </Button>
      </div>
    </form>
  );
}

/** Formulir biaya rekanan klinik atau lab (US-810 AC1): jenis, nominal Rupiah (kecuali tanpa biaya), berlaku mulai. */
function FormBiayaRekanan({ partnerId, api, onSelesai }: { readonly partnerId: string; readonly api: KlienKeuanganRekanan; readonly onSelesai: (t: string) => void }) {
  const idJenis = useId();
  const [jenis, setJenis] = useState<JenisBiayaRekanan>("monthly_subscription");
  const [nilai, setNilai] = useState("");
  const [mulai, setMulai] = useState("");
  const [gNilai, setGNilai] = useState<string | undefined>(undefined);
  const [gMulai, setGMulai] = useState<string | undefined>(undefined);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const berbayar = jenis !== "none";
  const kirim = async () => {
    const nominal = berbayar ? nominalRupiah(nilai) : null;
    const iso = berlakuMulaiKeIso(mulai);
    setGNilai(berbayar && nominal === null ? "Isi nominal Rupiah tanpa desimal, Rp0 atau lebih." : undefined);
    setGMulai(iso === undefined ? "Tanggal mulai berlaku tidak valid." : undefined);
    if ((berbayar && nominal === null) || iso === undefined) return;
    setSibuk(true);
    const h = await api.aturBiayaRekanan(partnerId, jenis, nominal, iso);
    setSibuk(false);
    if (!h.ok) {
      setGNilai(h.isian.find((e) => e.field === "amount_idr")?.message);
      setGMulai(h.isian.find((e) => e.field === "effective_from")?.message);
      setGalat(h);
      return;
    }
    setGalat(null);
    setNilai("");
    setMulai("");
    onSelesai(iso === null ? "Biaya rekanan baru berlaku sekarang." : "Biaya rekanan baru tersimpan dan berlaku pada waktu yang dipilih.");
  };
  return (
    <form
      className="bo-form bo-form-sempit"
      noValidate
      aria-label="Atur biaya rekanan"
      onSubmit={(e) => {
        e.preventDefault();
        void kirim();
      }}
    >
      <GalatAlert galat={galat} judul="Biaya rekanan belum tersimpan" />
      <div className="bo-grid-2">
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idJenis}>
            Jenis biaya rekanan
          </label>
          <select
            id={idJenis}
            className="rs-field__input"
            value={jenis}
            onChange={(e) => {
              const v = JENIS_BIAYA_REKANAN.find((j) => j.kode === e.target.value)?.kode ?? "monthly_subscription";
              setJenis(v);
              setGNilai(undefined);
              if (v === "none") setNilai("");
            }}
          >
            {JENIS_BIAYA_REKANAN.map((j) => (
              <option key={j.kode} value={j.kode}>
                {j.label}
              </option>
            ))}
          </select>
        </div>
        {berbayar ? (
          <TextField
            label={jenis === "monthly_subscription" ? "Nominal per bulan (Rp)" : "Nominal per pendaftaran (Rp)"}
            inputMode="numeric"
            autoComplete="off"
            value={nilai}
            onChange={(e) => {
              setNilai(e.target.value);
              setGNilai(undefined);
            }}
            hint={jenis === "monthly_subscription" ? "Contoh 500000. Boleh 0." : "Contoh 25000. Boleh 0."}
            {...(gNilai === undefined ? {} : { error: gNilai })}
          />
        ) : null}
      </div>
      <BerlakuMulai nilai={mulai} onUbah={setMulai} galat={gMulai} />
      <div className="bo-tombol-baris">
        <Button type="submit" variant="secondary" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan biaya rekanan
        </Button>
      </div>
    </form>
  );
}

/**
 * Formulir profil pajak (klinik atau Ruang Sehat): status PKP, NPWP 16 angka bila PKP, berlaku mulai.
 *
 * TD-630: status PKP terisi dari profil yang berlaku sekarang (`berlaku`), supaya perubahan dimulai dari keadaan saat
 * ini. NPWP tidak dapat diisi ulang karena server hanya mengirim 4 digit terakhir (NPWP lengkap tidak pernah ke
 * browser); 4 digit itu ditampilkan sebagai acuan dan NPWP diketik ulang bila PKP. Pemanggil memasang `key` dari ID
 * profil berlaku supaya isian awal ikut berganti sesudah profil baru tersimpan.
 */
export function FormProfilPajak({
  simpan,
  onSelesai,
  berlaku = null,
}: {
  readonly simpan: (pkp: boolean, npwp: string | null, berlakuMulai: string | null) => Promise<{ readonly ok: true } | Gagal>;
  readonly onSelesai: (t: string) => void;
  /** Profil pajak yang berlaku sekarang; `null` bila belum ada (formulir mulai dari Bukan PKP). */
  readonly berlaku?: { readonly is_pkp: boolean; readonly npwp_last4?: string | null | undefined } | null;
}) {
  const [pkp, setPkp] = useState(berlaku?.is_pkp ?? false);
  const akhirNpwp = berlaku?.is_pkp === true && berlaku.npwp_last4 !== null && berlaku.npwp_last4 !== undefined ? berlaku.npwp_last4 : null;
  const [npwp, setNpwp] = useState("");
  const [mulai, setMulai] = useState("");
  const [gi, setGi] = useState<Partial<Record<IsianPajak, string>>>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);
  const kirim = async () => {
    const g: Partial<Record<IsianPajak, string>> = {};
    const angka = hanyaAngka(npwp);
    if (pkp && !npwpSah(npwp)) g.npwp = "NPWP wajib 16 angka untuk Pengusaha Kena Pajak.";
    if (!pkp && angka !== "" && !npwpSah(npwp)) g.npwp = "NPWP harus 16 angka, atau kosongkan.";
    const iso = berlakuMulaiKeIso(mulai);
    if (iso === undefined) g.effective_from = "Tanggal mulai berlaku tidak valid.";
    setGi(g);
    setGalat(null);
    if (Object.keys(g).length > 0 || iso === undefined) return;
    setSibuk(true);
    const h = await simpan(pkp, angka === "" ? null : angka, iso);
    setSibuk(false);
    if (!h.ok) {
      setGi(petakanIsian<IsianPajak>(h.isian, ["npwp", "effective_from"]));
      setGalat(h);
      return;
    }
    setNpwp("");
    setMulai("");
    // Profil mendatang tidak mengganti profil berlaku: isian kembali ke profil berlaku (profil segera memasang ulang lewat `key`).
    setPkp(berlaku?.is_pkp ?? false);
    onSelesai("Profil pajak tersimpan.");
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
      <GalatAlert galat={galat} judul="Profil pajak belum tersimpan" />
      <p className="bo-sub">
        {berlaku === null
          ? "Belum ada profil pajak yang berlaku. Isi status PKP lalu simpan."
          : `Terisi dari profil yang berlaku sekarang: ${berlaku.is_pkp ? `PKP${akhirNpwp === null ? "" : ` · NPWP •••• ${akhirNpwp}`}` : "Bukan PKP"}.`}
      </p>
      <Checkbox label="Pengusaha Kena Pajak (PKP)" checked={pkp} onChange={(e) => { setPkp(e.target.checked); }} />
      <div className="bo-grid-2">
        <TextField
          label={pkp ? "NPWP" : "NPWP (opsional)"}
          inputMode="numeric"
          autoComplete="off"
          value={npwp}
          maxLength={24}
          onChange={(e) => { setNpwp(e.target.value); }}
          hint={
            pkp && akhirNpwp !== null
              ? `Ketik ulang 16 angka NPWP. NPWP berlaku berakhiran ${akhirNpwp}; nomor lengkap tidak pernah ditampilkan.`
              : "16 angka. Setelah tersimpan hanya 4 digit terakhir yang tampil."
          }
          {...(gi.npwp === undefined ? {} : { error: gi.npwp })}
        />
        <BerlakuMulai nilai={mulai} onUbah={setMulai} galat={gi.effective_from} />
      </div>
      <div className="bo-tombol-baris">
        <Button type="submit" variant="secondary" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan profil pajak
        </Button>
      </div>
    </form>
  );
}
