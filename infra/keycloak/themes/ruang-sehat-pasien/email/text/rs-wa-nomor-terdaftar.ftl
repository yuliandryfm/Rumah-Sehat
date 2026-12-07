<#ftl output_format="plainText">
<#-- Pemberitahuan nomor WhatsApp terdaftar (rs-wa-enroll, KEPUTUSAN-783): hanya empat digit terakhir, tanpa tautan. -->
${msg((rsWaPemulihan!false)?then("rsWaNomorTerdaftarPemulihanBody", "rsWaNomorTerdaftarBody"), rsWaHint)}
