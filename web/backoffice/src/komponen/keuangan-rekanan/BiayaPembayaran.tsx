"use client";

import { Alert, Badge, Button, RadioCard, RadioCardGroup, TextField, RingkasPonsel } from "@rs/ui";
import { useCallback, useEffect, useId, useMemo, useState } from "react";
import { buatKlienKeuanganRekanan, type Gagal, type Hasil, type KlienKeuanganRekanan, type TarifPembayaran } from "../../lib/keuangan-rekanan/klien.ts";
import {
  SEGMEN,
  berlakuMulaiKeIso,
  bpKePersen,
  contohBiaya,
  kodeBankSah,
  kodeLainSah,
  kodeMetode,
  labelJenisTarif,
  labelPembebanan,
  pembebananPasienUntuk,
  pembebananUntuk,
  persenKeBp,
  ringkasTarif,
  type JenisTarif,
  type KelompokMetode,
  type Segmen,
} from "../../lib/keuangan-rekanan/model.ts";
import { formatRupiah, uraiHarga } from "../../lib/katalog/model.ts";
import { formatWib } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { perluMasukLagi } from "../../lib/sesi.ts";
import { PesanGalat } from "../PesanGalat.tsx";

export interface BiayaPembayaranProps {
  readonly csrfToken: string;
  /** Segmen yang tampil pertama. Bawaan pasien. */
  readonly segmenAwal?: Segmen;
  /** Hanya untuk test. */
  readonly klien?: KlienKeuanganRekanan;
}

const JENIS: readonly JenisTarif[] = ["none", "fixed", "percent", "fixed_plus_percent"];

const URUTAN_SEGMEN: readonly Segmen[] = ["pasien", "korporat"];

const NAMA_BAWAAN: Readonly<Record<KelompokMetode, string>> = { va: "Virtual account", qris: "QRIS", kartu: "Kartu kredit", lain: "" };

/** Satu baris tarif kedua segmen (pembebanan sebagai kode; label mengikuti segmen). */
type Tarif = Omit<TarifPembayaran, "charged_to"> & { readonly charged_to: string };

/** Isian tarif kedua segmen; pembebanan sudah sesuai segmen (`pembebananUntuk` atau `pembebananPasienUntuk`). */
interface IsianSegmen {
  readonly method_code: string;
  readonly display_name: string;
  readonly fee_type: JenisTarif;
  readonly fixed_idr?: number;
  readonly percent_bp?: number;
}

interface BarisMetode {
  readonly kode: string;
  readonly sekarang: Tarif | null;
  readonly nanti: readonly Tarif[];
}

/** Baris per metode: tarif berlaku sekarang (terbaru yang sudah berlaku) dan tarif mendatang. */
function kelompokkan(tarif: readonly Tarif[], kini: number): BarisMetode[] {
  const kode = [...new Set(tarif.map((t) => t.method_code))].sort();
  return kode.map((k) => {
    const milik = tarif.filter((t) => t.method_code === k);
    return {
      kode: k,
      sekarang: milik.find((t) => Date.parse(t.effective_from) <= kini) ?? null,
      nanti: milik.filter((t) => Date.parse(t.effective_from) > kini).reverse(),
    };
  });
}

/**
 * Biaya layanan pembayaran per metode, berlaku-mulai, diatur Keuangan; dua segmen dengan aturan yang sama.
 * - Pasien (TD-749(g), AB-12, KEPUTUSAN-1802): metode selain QRIS ditambahkan ke total pasien; QRIS Rp0 bagi pasien dan
 *   MDR dipotong dari bagian rekanan.
 * - Korporat (CR-057 Paket 1C, US-1927): metode selain QRIS ditambahkan ke tagihan HR, nominal invoice tetap; QRIS
 *   dipotong dari bagian klinik (AC2, AC4).
 * Metode tanpa tarif berlaku tidak ditawarkan. Tanpa nilai awal (PT-36).
 */
export function BiayaPembayaran({ csrfToken, segmenAwal = "pasien", klien }: BiayaPembayaranProps) {
  const api = useMemo(() => klien ?? buatKlienKeuanganRekanan(csrfToken), [klien, csrfToken]);
  const [segmen, setSegmen] = useState<Segmen>(segmenAwal);

  return (
    <Halaman
      judul="Biaya layanan pembayaran"
      remah={<span>Keuangan</span>}
      bantu="Tarif biaya per metode pembayaran, diatur terpisah untuk pesanan pasien dan invoice korporat. Pembayaran yang sudah dibuat tetap memakai tarif saat itu."
    >
      <div role="group" aria-label="Segmen pembayar" className="bo-aksi bo-tab">
        {URUTAN_SEGMEN.map((s) => (
          <Button key={s} variant={s === segmen ? "primary" : "secondary"} aria-pressed={s === segmen} onClick={() => { setSegmen(s); }}>
            {SEGMEN[s].label}
          </Button>
        ))}
      </div>
      <PanelSegmen key={segmen} segmen={segmen} api={api} />
    </Halaman>
  );
}

function PanelSegmen({ segmen, api }: { readonly segmen: Segmen; readonly api: KlienKeuanganRekanan }) {
  const k = SEGMEN[segmen];
  const [tarif, setTarif] = useState<readonly Tarif[] | null>(null);
  const [ppnBiayaKosong, setPpnBiayaKosong] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [pesan, setPesan] = useState<string | null>(null);

  const muat = useCallback(async () => {
    if (segmen === "pasien") {
      const h = await api.tarifPembayaranPasien();
      if (h.ok) {
        setTarif(h.data);
        setGalat(null);
      } else setGalat(h);
      return;
    }
    const [h, pajak] = await Promise.all([api.tarifPembayaran(), api.pengaturanPajak()]);
    if (h.ok) {
      setTarif(h.data);
      setGalat(null);
    } else setGalat(h);
    if (pajak.ok) {
      const kini = Date.now();
      setPpnBiayaKosong(!pajak.data.fee_treatments.some((f) => f.fee_kind === "payment_fee" && Date.parse(f.effective_from) <= kini));
    }
  }, [api, segmen]);
  useEffect(() => {
    void muat();
  }, [muat]);

  const simpan = (isi: IsianSegmen, kelompok: KelompokMetode, b: string | null): Promise<Hasil<unknown>> =>
    segmen === "pasien"
      ? api.simpanTarifPembayaranPasien({ ...isi, charged_to: pembebananPasienUntuk(kelompok) }, b)
      : api.simpanTarifPembayaran({ ...isi, charged_to: pembebananUntuk(kelompok) }, b);

  const kini = Date.now();
  const baris = tarif === null ? [] : kelompokkan(tarif, kini);
  const adaBerlaku = baris.some((b) => b.sekarang !== null);
  const idJudul = `judul-tarif-${segmen}`;

  return (
    <>
      <p className="bo-bantu">{k.bantu}</p>
      {pesan === null ? null : (
        <Alert variant="success" title="Tersimpan">
          {pesan}
        </Alert>
      )}
      {galat === null ? null : (
        <Alert variant="danger" title="Tarif gagal dimuat">
          {galat.status === 403 ? "Menu ini hanya untuk sub-peran Keuangan." : <PesanGalat galat={galat} />}
        </Alert>
      )}
      {tarif === null ? null : (
        <>
          {adaBerlaku ? null : (
            <Alert variant="warning" title="Belum ada tarif berlaku">
              {k.tanpaTarif}
            </Alert>
          )}
          {segmen === "korporat" && ppnBiayaKosong ? (
            <Alert variant="warning" title="Perlakuan PPN biaya layanan pembayaran belum diisi">
              Metode selain QRIS tidak ditawarkan sampai perlakuan PPN biaya layanan pembayaran diisi di <a href="/pengaturan-pajak">Pengaturan pajak</a>.
            </Alert>
          ) : null}
          <section className="bo-bagian" aria-labelledby={idJudul}>
            <h2 id={idJudul}>Tarif per metode untuk {k.label.toLowerCase()}</h2>
            {baris.length === 0 ? (
              <p className="bo-sub">Belum ada tarif yang diisi.</p>
            ) : (
              <div className="bo-tabel-bungkus">
                <table className="bo-tabel rs-tabel-ringkas">
                  <caption className="bo-sr">Tarif biaya layanan pembayaran {k.label.toLowerCase()} per metode</caption>
                  <thead>
                    <tr>
                      <th scope="col">Metode</th>
                      <th scope="col" className="rs-kol-lebar">
                        Ditanggung
                      </th>
                      <th scope="col">Berlaku sekarang</th>
                      <th scope="col" className="rs-kol-lebar">
                        Mendatang
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {baris.map((b) => {
                      const acuan = b.sekarang ?? b.nanti[0] ?? null;
                      const label = acuan === null ? null : labelPembebanan(segmen, acuan.charged_to);
                      const ditanggung = label === null ? "-" : <Badge tone={label.tone}>{label.label}</Badge>;
                      const mendatang =
                        b.nanti.length === 0
                          ? "-"
                          : b.nanti.map((t) => (
                              <span key={t.payment_method_fee_id} className="bo-sub">
                                <span className="bo-angka">{ringkasTarif(t)}</span> mulai {formatWib(t.effective_from)}
                              </span>
                            ));
                      return (
                        <tr key={b.kode}>
                          <th scope="row" className="rs-sel-utama">
                            {acuan?.display_name ?? b.kode}
                            <span className="bo-sub">{b.kode}</span>
                            <RingkasPonsel
                              butir={[
                                { label: "Ditanggung", nilai: ditanggung, penuh: true },
                                { label: "Mendatang", nilai: mendatang, penuh: true },
                              ]}
                            />
                          </th>
                          <td className="rs-kol-lebar">{ditanggung}</td>
                          <td>
                            {b.sekarang === null ? (
                              <Badge tone="warning">Belum berlaku</Badge>
                            ) : (
                              <>
                                <strong className="bo-angka">{ringkasTarif(b.sekarang)}</strong>
                                <span className="bo-sub">sejak {formatWib(b.sekarang.effective_from)}</span>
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
            )}
          </section>
          <section className="bo-bagian" aria-labelledby={`${idJudul}-simpan`}>
            <h2 id={`${idJudul}-simpan`}>Simpan tarif</h2>
            <p className="bo-bantu">
              Tarif baru untuk metode yang sudah ada menggantikan tarif lama mulai waktu berlakunya. Untuk mengoreksi tarif, simpan tarif yang benar dengan
              waktu berlaku baru. Isi sesuai tarif yang disepakati dengan DOKU.
            </p>
            <FormTarif
              segmen={segmen}
              simpan={simpan}
              onSelesai={(t) => {
                setPesan(t);
                void muat();
              }}
            />
          </section>
        </>
      )}
    </>
  );
}

type GalatIsian = Partial<Record<"bank" | "kode" | "display_name" | "fixed_idr" | "percent_bp" | "effective_from", string>>;

const DESKRIPSI_KELOMPOK: Readonly<Record<Segmen, Readonly<Record<KelompokMetode, string>>>> = {
  pasien: {
    va: "Per bank; biaya ditambahkan ke total pasien",
    qris: "Pasien tidak dikenai biaya; dipotong dari bagian rekanan",
    kartu: "Biaya ditambahkan ke total pasien",
    lain: "Kode DOKU lain, misalnya e-wallet; biaya ditambahkan ke total pasien",
  },
  korporat: {
    va: "Per bank; biaya ditambahkan ke tagihan HR",
    qris: "HR tidak dikenai biaya; dipotong dari bagian klinik",
    kartu: "Biaya ditambahkan ke tagihan HR",
    lain: "",
  },
};

const JUDUL_KELOMPOK: Readonly<Record<KelompokMetode, string>> = { va: "Virtual account", qris: "QRIS", kartu: "Kartu kredit", lain: "Metode lain" };

function FormTarif({
  segmen,
  simpan,
  onSelesai,
}: {
  readonly segmen: Segmen;
  readonly simpan: (isi: IsianSegmen, kelompok: KelompokMetode, berlakuMulai: string | null) => Promise<Hasil<unknown>>;
  readonly onSelesai: (t: string) => void;
}) {
  const k = SEGMEN[segmen];
  const idJenis = useId();
  const [kelompok, setKelompok] = useState<KelompokMetode>("va");
  const [bank, setBank] = useState("");
  const [kodeLain, setKodeLain] = useState("");
  const [nama, setNama] = useState("");
  const [namaDiubah, setNamaDiubah] = useState(false);
  const [jenis, setJenis] = useState<JenisTarif>("fixed");
  const [tetap, setTetap] = useState("");
  const [persen, setPersen] = useState("");
  const [mulai, setMulai] = useState("");
  const [gi, setGi] = useState<GalatIsian>({});
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const pakaiTetap = jenis === "fixed" || jenis === "fixed_plus_percent";
  const pakaiPersen = jenis === "percent" || jenis === "fixed_plus_percent";
  const pembebanan = labelPembebanan(segmen, segmen === "pasien" ? pembebananPasienUntuk(kelompok) : pembebananUntuk(kelompok));
  const qris = kelompok === "qris";
  const isianKode = kelompok === "lain" ? kodeLain : bank;
  const namaBawaan = kelompok === "va" && bank.trim() !== "" ? `${NAMA_BAWAAN.va} ${bank.trim().toUpperCase()}` : NAMA_BAWAAN[kelompok];
  const namaTampil = namaDiubah ? nama : namaBawaan;

  const nilaiTetap = pakaiTetap ? uraiHarga(tetap) : null;
  const nilaiBp = pakaiPersen ? persenKeBp(persen) : undefined;
  const pratinjauSah = (!pakaiTetap || nilaiTetap !== null) && (!pakaiPersen || nilaiBp !== undefined);
  const biayaContoh = pratinjauSah ? contohBiaya({ fee_type: jenis, fixed_idr: nilaiTetap, percent_bp: nilaiBp ?? null }, k.contohDasar) : null;
  const contohLabel = segmen === "pasien" ? "Contoh harga layanan" : "Contoh invoice";

  const kirim = async () => {
    const g: GalatIsian = {};
    if (kelompok === "va" && !kodeBankSah(bank)) g.bank = "Isi kode bank sesuai DOKU, misalnya BCA atau BANK_MANDIRI.";
    if (kelompok === "lain" && !kodeLainSah(kodeLain)) g.kode = "Isi kode metode sesuai DOKU: huruf, angka, atau garis bawah, misalnya EMONEY_OVO.";
    if (namaTampil.trim() === "") g.display_name = `Isi nama metode yang tampil ke ${k.pembayar}.`;
    if (pakaiTetap && nilaiTetap === null) g.fixed_idr = "Isi biaya tetap dalam rupiah tanpa desimal.";
    if (pakaiPersen && nilaiBp === undefined) g.percent_bp = "Isi persentase 0 sampai 100, paling banyak dua desimal, misalnya 0,7.";
    const iso = berlakuMulaiKeIso(mulai);
    if (iso === undefined) g.effective_from = "Tanggal mulai berlaku tidak valid.";
    setGi(g);
    if (Object.keys(g).length > 0 || iso === undefined) return;
    setSibuk(true);
    const h = await simpan(
      {
        method_code: kodeMetode(kelompok, isianKode),
        display_name: namaTampil.trim(),
        fee_type: jenis,
        ...(pakaiTetap && nilaiTetap !== null ? { fixed_idr: nilaiTetap } : {}),
        ...(pakaiPersen && nilaiBp !== undefined ? { percent_bp: nilaiBp } : {}),
      },
      kelompok,
      iso,
    );
    setSibuk(false);
    if (!h.ok) {
      const dari = (f: string) => h.isian.find((e) => e.field === f)?.message;
      const gs: GalatIsian = {};
      const isi = (kunci: keyof GalatIsian, f: string) => {
        const m = dari(f);
        if (m !== undefined) gs[kunci] = m;
      };
      isi(kelompok === "lain" ? "kode" : "bank", "method_code");
      isi("display_name", "display_name");
      isi("fixed_idr", "fixed_idr");
      isi("percent_bp", "percent_bp");
      isi("effective_from", "effective_from");
      setGi(gs);
      setGalat(h);
      return;
    }
    setGalat(null);
    setTetap("");
    setPersen("");
    setMulai("");
    onSelesai(`Tarif ${namaTampil.trim()} untuk ${k.label.toLowerCase()} tersimpan.`);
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
        <Alert variant="danger" title="Tarif belum tersimpan">
          <PesanGalat galat={perluMasukLagi(galat) ? galat : { ...galat, pesan: galat.isian.find((e) => e.field === "charged_to")?.message ?? galat.pesan }} />
        </Alert>
      )}
      <RadioCardGroup legend="Metode" className="bo-metode-pilih">
        {k.kelompok.map((kel) => (
          <RadioCard
            key={kel}
            name={`kelompok-metode-${segmen}`}
            title={JUDUL_KELOMPOK[kel]}
            description={DESKRIPSI_KELOMPOK[segmen][kel]}
            checked={kelompok === kel}
            onChange={() => { setKelompok(kel); }}
          />
        ))}
      </RadioCardGroup>
      <div className="bo-grid-2">
        {kelompok === "va" ? (
          <TextField
            label="Kode bank di DOKU"
            value={bank}
            onChange={(e) => { setBank(e.target.value); }}
            hint={`Kode metode: ${kodeMetode("va", bank === "" ? "<KODE>" : bank)}`}
            autoComplete="off"
            {...(gi.bank === undefined ? {} : { error: gi.bank })}
          />
        ) : null}
        {kelompok === "lain" ? (
          <TextField
            label="Kode metode di DOKU"
            value={kodeLain}
            onChange={(e) => { setKodeLain(e.target.value); }}
            hint={kodeLain.trim() === "" ? "Sesuai kode metode pembayaran di DOKU." : `Kode metode: ${kodeMetode("lain", kodeLain)}`}
            autoComplete="off"
            {...(gi.kode === undefined ? {} : { error: gi.kode })}
          />
        ) : null}
        <TextField
          label={`Nama metode untuk ${k.pembayar}`}
          value={namaTampil}
          maxLength={100}
          onChange={(e) => {
            setNama(e.target.value);
            setNamaDiubah(true);
          }}
          {...(gi.display_name === undefined ? {} : { error: gi.display_name })}
        />
      </div>
      <div className="bo-grid-2">
        <div className="rs-field">
          <label className="rs-field__label" htmlFor={idJenis}>
            Jenis tarif
          </label>
          <select id={idJenis} className="rs-field__input" value={jenis} onChange={(e) => { setJenis(JENIS.find((j) => j === e.target.value) ?? "none"); }}>
            {JENIS.map((j) => (
              <option key={j} value={j}>
                {labelJenisTarif(j, segmen)}
              </option>
            ))}
          </select>
        </div>
        <div className="bo-grid-2">
          {pakaiTetap ? (
            <TextField
              label="Biaya tetap (Rp)"
              inputMode="numeric"
              value={tetap}
              onChange={(e) => { setTetap(e.target.value); }}
              {...(gi.fixed_idr === undefined ? {} : { error: gi.fixed_idr })}
            />
          ) : null}
          {pakaiPersen ? (
            <TextField
              label="Persentase (%)"
              inputMode="decimal"
              value={persen}
              onChange={(e) => { setPersen(e.target.value); }}
              hint={`Dari ${k.dasar}, misalnya 0,7`}
              {...(gi.percent_bp === undefined ? {} : { error: gi.percent_bp })}
            />
          ) : null}
        </div>
      </div>
      <div className="bo-contoh-hitung" aria-live="polite">
        <p>
          <strong>Ditanggung:</strong> <Badge tone={pembebanan.tone}>{pembebanan.label}</Badge>
        </p>
        {biayaContoh === null ? (
          <p className="bo-sub">Isi tarif untuk melihat contoh perhitungan.</p>
        ) : qris ? (
          <p className="bo-sub">
            {contohLabel} {formatRupiah(k.contohDasar)}: {k.pembayar} membayar <span className="bo-angka">{formatRupiah(k.contohDasar)}</span>; bagian {k.rekanan}{" "}
            dikurangi <span className="bo-angka">{formatRupiah(biayaContoh)}</span>.
          </p>
        ) : (
          <p className="bo-sub">
            {contohLabel} {formatRupiah(k.contohDasar)}: biaya {formatRupiah(biayaContoh)}, {k.pembayar} membayar{" "}
            <span className="bo-angka">{formatRupiah(k.contohDasar + biayaContoh)}</span>.
          </p>
        )}
        {pakaiPersen && nilaiBp !== undefined ? <p className="bo-sub">Tersimpan sebagai {bpKePersen(nilaiBp)} ({nilaiBp} basis poin).</p> : null}
      </div>
      <TextField
        label="Berlaku mulai (opsional)"
        type="datetime-local"
        value={mulai}
        onChange={(e) => { setMulai(e.target.value); }}
        hint="Kosongkan untuk berlaku segera. Tanggal lampau tidak diterima. Waktu dalam WIB."
        {...(gi.effective_from === undefined ? {} : { error: gi.effective_from })}
      />
      <div className="bo-tombol-baris">
        <Button type="submit" loading={sibuk} loadingLabel="Menyimpan...">
          Simpan tarif
        </Button>
      </div>
    </form>
  );
}
