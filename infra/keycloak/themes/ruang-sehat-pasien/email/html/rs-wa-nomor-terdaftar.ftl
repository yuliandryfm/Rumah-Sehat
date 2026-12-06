<#import "template.ftl" as layout>
<#-- Pemberitahuan nomor WhatsApp terdaftar (rs-wa-enroll, KEPUTUSAN-783): hanya empat digit terakhir, tanpa tautan. -->
<@layout.emailLayout>
${kcSanitize(msg((rsWaPemulihan!false)?then("rsWaNomorTerdaftarPemulihanBodyHtml", "rsWaNomorTerdaftarBodyHtml"), rsWaHint))?no_esc}
</@layout.emailLayout>
