"use client";

import { RC } from "@rs/api-client";
import { Alert, Button, Card, Checkbox, Icon, TextField, RingkasPonsel } from "@rs/ui";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { formatRupiah } from "../../lib/katalog/model.ts";
import { buatKlienMutasi, type DetailMutasi, type Gagal, type InvoiceTerbuka, type KlienMutasi } from "../../lib/mutasi/klien.ts";
import { nilaiBaris, pengirimCocok, uraiRupiah, type HasilBaris } from "../../lib/mutasi/model.ts";
import { formatTanggal } from "../../lib/verifikasi/model.ts";
import { Halaman } from "../Halaman.tsx";
import { PesanGalat } from "../PesanGalat.tsx";

export interface FormAlokasiProps {
  readonly csrfToken: string;
  readonly entryId: string;
  /** Hanya untuk test. */
  readonly klien?: KlienMutasi;
  /** Hanya untuk test: dipanggil setelah tersimpan (bawaan: kembali ke detail mutasi). */
  readonly onTersimpan?: () => void;
  /** Hanya untuk test: kunci permintaan tetap. */
  readonly kunci?: string;
}

interface Pilihan {
  readonly invoice: InvoiceTerbuka;
  readonly teks: string;
}

function HasilIsian({ h }: { readonly h: HasilBaris }) {
  switch (h.jenis) {
    case "kosong":
      return null;
    case "tidak-valid":
      return (
        <p className="bo-hasil bo-hasil--danger">
          <span aria-hidden="true">✕</span>
          <span>Isi nominal Rupiah bulat lebih dari 0.</span>
        </p>
      );
    case "pas":
      return (
        <p className="bo-hasil bo-hasil--sukses">
          <span aria-hidden="true">✓</span>
          <span>Pas. Invoice Lunas setelah disetujui.</span>
        </p>
      );
    case "kurang":
      return (
        <p className="bo-hasil bo-hasil--warning">
          <span aria-hidden="true">!</span>
          <span>Kurang {formatRupiah(h.kurang)}. Ditandai Dibayar sebagian.</span>
        </p>
      );
    case "lebih":
      return (
        <p className="bo-hasil bo-hasil--danger">
          <span aria-hidden="true">✕</span>
          <span>Maksimal sebesar sisa tagihan {formatRupiah(h.maks)}.</span>
        </p>
      );
  }
}

/**
 * Alokasi mutasi ke satu atau beberapa invoice (US-1910 AC1a, AC2, AC3; Q2 = b): nominal per invoice paling banyak
 * sisa tagihannya, total paling banyak sisa mutasi; sisa transfer tetap di mutasi sebagai "perlu tindak lanjut". Bila
 * nama pengirim tidak cocok dengan perusahaan invoice atau alokasi menyentuh lebih dari satu perusahaan, admin wajib
 * mencentang konfirmasi lintas perusahaan (Q5 = A; dicatat di audit trail). Alokasi berlaku setelah disetujui orang
 * kedua. Server tetap memutuskan semua batas (`3141`, `3142`, `3146`).
 */
export function FormAlokasi({ csrfToken, entryId, klien, onTersimpan, kunci }: FormAlokasiProps) {
  const api = useMemo(() => klien ?? buatKlienMutasi(csrfToken), [klien, csrfToken]);
  const router = useRouter();
  const kunciPermintaan = useRef<string>(kunci ?? crypto.randomUUID());
  const [mutasi, setMutasi] = useState<DetailMutasi | null>(null);
  const [galatMuat, setGalatMuat] = useState<Gagal | null>(null);
  const [cari, setCari] = useState("");
  const [invoice, setInvoice] = useState<readonly InvoiceTerbuka[] | null>(null);
  const [pilihan, setPilihan] = useState<readonly Pilihan[]>([]);
  const [lintas, setLintas] = useState(false);
  const [galat, setGalat] = useState<Gagal | null>(null);
  const [sibuk, setSibuk] = useState(false);

  const muatInvoice = useCallback(
    async (q: string): Promise<void> => {
      const h = await api.invoiceTerbuka(q);
      if (h.ok) setInvoice(h.data);
      else setGalatMuat(h);
    },
    [api],
  );

  useEffect(() => {
    void api.detail(entryId).then((h) => {
      if (!h.ok) {
        setGalatMuat(h);
        return;
      }
      setMutasi(h.data);
      const berita = h.data.entry.transfer_note ?? "";
      const nomor = /IV-\d{6}-[A-Z0-9]{6}/.exec(berita.toUpperCase());
      const awal = nomor === null ? "" : nomor[0];
      setCari(awal);
      void muatInvoice(awal);
    });
  }, [api, entryId, muatInvoice]);

  if (mutasi === null) {
    return galatMuat === null ? (
      <Card loading aria-label="Memuat mutasi" />
    ) : (
      <Alert variant="danger" title="Mutasi gagal dimuat">
        <PesanGalat galat={galatMuat} />
      </Alert>
    );
  }
  const m = mutasi.entry;
  const sisaMutasi = m.unallocated_idr;
  const baris = pilihan.map((p) => {
    const n = uraiRupiah(p.teks);
    return { p, n, hasil: nilaiBaris(n, p.invoice.remaining_idr, p.teks) };
  });
  const total = baris.reduce((s, b) => s + (b.n ?? 0), 0);
  const sisaSetelah = sisaMutasi - total;
  const adaGalatBaris = baris.some((b) => b.hasil.jenis === "tidak-valid" || b.hasil.jenis === "lebih" || b.hasil.jenis === "kosong");
  const perusahaanHidup = mutasi.allocations
    .filter((a) => a.status === "pending_approval" || a.status === "effective" || a.status === "reversal_pending")
    .map((a) => a.corporate_client_id);
  const perusahaan = new Set([...perusahaanHidup, ...pilihan.map((p) => p.invoice.corporate_client_id)]);
  const tidakCocok = pilihan.filter((p) => !pengirimCocok(m.payer_name, p.invoice.company_legal_name));
  const perluKonfirmasi = pilihan.length > 0 && (perusahaan.size > 1 || tidakCocok.length > 0);
  const melebihi = sisaSetelah < 0;
  const bolehKirim = m.status === "effective" && pilihan.length > 0 && !adaGalatBaris && !melebihi && (!perluKonfirmasi || lintas);

  const pilih = (inv: InvoiceTerbuka, ya: boolean): void => {
    setPilihan((lama) => (ya ? [...lama, { invoice: inv, teks: "" }] : lama.filter((p) => p.invoice.b2b_invoice_id !== inv.b2b_invoice_id)));
    setLintas(false);
  };
  const ubahTeks = (id: string, teks: string): void => {
    setPilihan((lama) => lama.map((p) => (p.invoice.b2b_invoice_id === id ? { ...p, teks } : p)));
  };

  const kirim = async (): Promise<void> => {
    if (sibuk || !bolehKirim) return;
    setSibuk(true);
    setGalat(null);
    const h = await api.alokasikan(
      m.bank_statement_entry_id,
      kunciPermintaan.current,
      baris.map((b) => ({ b2b_invoice_id: b.p.invoice.b2b_invoice_id, amount_idr: b.n ?? 0 })),
      perluKonfirmasi && lintas,
    );
    setSibuk(false);
    if (!h.ok) {
      setGalat(h);
      // Isi berubah setelah galat: kunci baru supaya kiriman berikutnya tidak dianggap kiriman ulang.
      if (h.kode !== RC.kunciIdempotensiDipakai) kunciPermintaan.current = kunci ?? crypto.randomUUID();
      if (h.kode === RC.alokasiMelebihiTagihan || h.kode === RC.invoiceTidakMenerimaPembayaran) void muatInvoice(cari);
      return;
    }
    if (onTersimpan !== undefined) onTersimpan();
    else router.push(`/mutasi-bank/${m.bank_statement_entry_id}`);
  };

  return (
    <Halaman
      judul="Alokasikan ke invoice"
      remah={
        <>
          <Link href="/mutasi-bank" prefetch={false}>
            Mutasi bank
          </Link>
          <Icon name="chevron_right" size={16} />
          <Link href={`/mutasi-bank/${m.bank_statement_entry_id}`} prefetch={false}>
            {m.bank_reference}
          </Link>
          <Icon name="chevron_right" size={16} />
          <span>Alokasikan</span>
        </>
      }
    >
      <p className="bo-bantu">
        Pilih satu atau beberapa invoice dan isi nominalnya. Alokasi berlaku setelah disetujui orang kedua. Invoice Lunas hanya bila total alokasi berlaku sama
        dengan total invoice.
      </p>
      <div className="bo-panel bo-panel--sorot">
        <div className="bo-judul-baris">
          <div>
            <strong>{m.bank_reference}</strong> · {m.payer_name} · Rek. •••• {m.payer_account_last4}
            <span className="bo-sub">
              {m.destination_bank_name} •••• {m.destination_account_last4} · tanggal valuta {formatTanggal(m.value_date)}
              {m.transfer_note === null || m.transfer_note === undefined ? "" : ` · berita "${m.transfer_note}"`}
            </span>
          </div>
          <dl className="bo-dl">
            <dt>Nominal</dt>
            <dd className="bo-angka">{formatRupiah(m.amount_idr)}</dd>
            <dt>Sisa untuk dialokasikan</dt>
            <dd className="bo-angka">
              <strong>{formatRupiah(sisaMutasi)}</strong>
            </dd>
          </dl>
        </div>
      </div>
      {m.status !== "effective" ? (
        <Alert variant="warning" title="Mutasi belum berlaku">
          Mutasi hanya dapat dialokasikan setelah disetujui orang kedua dan belum dibalik.
        </Alert>
      ) : null}
      <form
        className="bo-cari"
        role="search"
        onSubmit={(e) => {
          e.preventDefault();
          void muatInvoice(cari);
        }}
      >
        <TextField label="Cari invoice (nomor atau perusahaan)" value={cari} maxLength={100} onChange={(e) => { setCari(e.target.value); }} />
        <Button variant="secondary" type="submit">
          Cari
        </Button>
      </form>
      {invoice === null ? (
        <Card loading aria-label="Memuat invoice" />
      ) : (
        <div className="bo-tabel-bungkus">
          <table className="bo-tabel rs-tabel-ringkas rs-tabel-ringkas--aksi-bawah bo-tabel-isian bo-tabel-isian--pilih">
            <caption className="bo-sr">Invoice yang dapat dialokasikan</caption>
            <thead>
              <tr>
                <th scope="col">
                  <span className="bo-sr">Pilih</span>
                </th>
                <th scope="col">Invoice</th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Total
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Sudah dibayar
                </th>
                <th scope="col" className="bo-kanan rs-kol-lebar">
                  Sisa tagihan
                </th>
                <th scope="col">Nominal dialokasikan</th>
              </tr>
            </thead>
            <tbody>
              {[...pilihan.map((p) => p.invoice), ...invoice.filter((i) => !pilihan.some((p) => p.invoice.b2b_invoice_id === i.b2b_invoice_id))].map((i) => {
                const b = baris.find((x) => x.p.invoice.b2b_invoice_id === i.b2b_invoice_id);
                return (
                  <tr key={i.b2b_invoice_id} className={b === undefined ? undefined : "bo-baris-pilih"}>
                    <td className="rs-sel-pilih">
                      <input
                        className="bo-centang"
                        type="checkbox"
                        checked={b !== undefined}
                        disabled={i.remaining_idr <= 0 && b === undefined}
                        aria-label={`Pilih ${i.invoice_number}`}
                        onChange={(e) => { pilih(i, e.target.checked); }}
                      />
                    </td>
                    <th scope="row" className="rs-sel-utama">
                      {i.invoice_number}
                      <span className="bo-sub">
                        {i.company_legal_name} · {i.service_name} · jatuh tempo {formatTanggal(i.due_date)}
                      </span>
                      <RingkasPonsel
                        butir={[
                          { label: "Total", nilai: <span className="bo-angka">{formatRupiah(i.total_idr)}</span> },
                          {
                            label: "Sudah dibayar",
                            nilai: (
                              <span className="bo-angka">
                                {formatRupiah(i.paid_idr)} (menunggu: {formatRupiah(i.pending_idr)})
                              </span>
                            ),
                          },
                          {
                            label: "Sisa tagihan",
                            nilai: (
                              <strong className="bo-angka">{formatRupiah(i.remaining_idr)}</strong>
                            ),
                          },
                        ]}
                      />
                    </th>
                    <td className="bo-kanan bo-angka rs-kol-lebar">{formatRupiah(i.total_idr)}</td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">
                      {formatRupiah(i.paid_idr)}
                      <span className="bo-sub">menunggu: {formatRupiah(i.pending_idr)}</span>
                    </td>
                    <td className="bo-kanan bo-angka rs-kol-lebar">
                      <strong>{formatRupiah(i.remaining_idr)}</strong>
                    </td>
                    <td className="rs-sel-aksi">
                      {b === undefined ? (
                        <span className="bo-sub">Centang untuk mengisi</span>
                      ) : (
                        <>
                          {/* Judul kolom tersembunyi di ponsel: label tampak untuk isian (nama aksesibel tetap aria-label). */}
                          <label className="bo-label-ponsel" htmlFor={`nominal-${i.b2b_invoice_id}`}>
                            Nominal
                          </label>
                          <div className="bo-isian-uang" aria-invalid={b.hasil.jenis === "lebih" || b.hasil.jenis === "tidak-valid" ? true : undefined}>
                            <span>Rp</span>
                            <input
                              id={`nominal-${i.b2b_invoice_id}`}
                              inputMode="numeric"
                              value={b.p.teks}
                              aria-label={`Nominal untuk ${i.invoice_number}`}
                              onChange={(e) => { ubahTeks(i.b2b_invoice_id, e.target.value); }}
                            />
                          </div>
                          <HasilIsian h={b.hasil} />
                          {b.hasil.jenis === "lebih" || b.hasil.jenis === "kosong" ? (
                            <Button variant="text" onClick={() => { ubahTeks(i.b2b_invoice_id, String(Math.min(i.remaining_idr, Math.max(sisaMutasi - (total - (b.n ?? 0)), 0)))); }}>
                              Isi {formatRupiah(Math.min(i.remaining_idr, Math.max(sisaMutasi - (total - (b.n ?? 0)), 0)))}
                            </Button>
                          ) : null}
                        </>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
          {invoice.length === 0 && pilihan.length === 0 ? <p className="bo-sub">Tidak ada invoice Terbit yang cocok. Ubah kata kunci.</p> : null}
        </div>
      )}
      {perluKonfirmasi ? (
        <Alert variant="warning" title="Alokasi lintas perusahaan">
          {tidakCocok.length > 0
            ? `Nama pengirim "${m.payer_name}" berbeda dengan perusahaan invoice ${tidakCocok.map((p) => `${p.invoice.invoice_number} (${p.invoice.company_legal_name})`).join(", ")}.`
            : "Transfer ini dialokasikan ke invoice lebih dari satu perusahaan."}{" "}
          Pastikan transfer memang untuk invoice ini (misalnya dibayar perusahaan induk). Konfirmasi Anda dicatat di audit trail.
          <Checkbox label="Saya sudah memastikan transfer ini memang untuk invoice perusahaan tersebut." checked={lintas} onChange={(e) => { setLintas(e.target.checked); }} />
        </Alert>
      ) : null}
      {melebihi ? (
        <Alert variant="danger" title={`Total alokasi melebihi sisa mutasi ${formatRupiah(-sisaSetelah)}`}>
          Satu transfer tidak dapat dialokasikan melebihi nominalnya. Kurangi salah satu alokasi.
        </Alert>
      ) : sisaSetelah > 0 && pilihan.length > 0 && !adaGalatBaris ? (
        <Alert variant="info" title="Sisa transfer tetap di mutasi">
          {formatRupiah(sisaSetelah)} tetap tercatat di mutasi sebagai sisa yang perlu tindak lanjut sampai dialokasikan ke invoice lain.
        </Alert>
      ) : null}
      {galat === null ? null : (
        <Alert variant="danger" title="Alokasi belum tersimpan">
          <PesanGalat galat={galat} />
        </Alert>
      )}
      <div className="bo-kaki-alokasi">
        <dl>
          <div>
            <dt>Sisa mutasi</dt>
            <dd>{formatRupiah(sisaMutasi)}</dd>
          </div>
          <div>
            <dt>Total dialokasikan</dt>
            <dd>{formatRupiah(total)}</dd>
          </div>
          <div>
            <dt>Sisa setelah alokasi</dt>
            <dd className={melebihi ? "bo-nilai-danger" : undefined}>{melebihi ? `−${formatRupiah(-sisaSetelah)}` : formatRupiah(sisaSetelah)}</dd>
          </div>
        </dl>
        <span className="bo-grow" />
        <Link className="rs-btn rs-btn--secondary" href={`/mutasi-bank/${m.bank_statement_entry_id}`} prefetch={false}>
          Batal
        </Link>
        <Button loading={sibuk} loadingLabel="Menyimpan..." disabled={!bolehKirim} onClick={() => void kirim()}>
          Simpan dan kirim untuk persetujuan
        </Button>
      </div>
    </Halaman>
  );
}
