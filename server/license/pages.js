// The pages people see in their browser (after a payment, a beta link, the legal notice), in
// their language: the `lang` the app put in the link, else the browser's (Accept-Language, in
// its order of preference), else English.

export const LANGS = ["en", "fr", "de", "es", "it", "pt"]

/** The page's language: `?lang=xx`, else the first of the browser's languages we have. */
export function langOf(req, url) {
  const asked = url && url.searchParams.get("lang")
  if (asked && LANGS.includes(asked.toLowerCase())) return asked.toLowerCase()
  const wanted = String(req.headers.get("accept-language") || "")
    .split(",")
    .map((part, i) => {
      const [tag, ...params] = part.trim().split(";")
      const q = params.map(p => p.trim()).find(p => p.startsWith("q="))
      return { code: tag.trim().slice(0, 2).toLowerCase(), q: q ? parseFloat(q.slice(2)) || 0 : 1, i }
    })
    .filter(x => x.code && x.q > 0)
    .sort((a, b) => b.q - a.q || a.i - b.i)
  return (wanted.find(x => LANGS.includes(x.code)) || { code: "en" }).code
}

/** Stripe's name for the language of its checkout and subscription pages. */
export function stripeLocale(lang) {
  return { fr: "fr", de: "de", es: "es", it: "it", pt: "pt-BR" }[lang] || "en"
}

/** The texts of the payment pages, the beta page and the legal notice. */
export const TEXT = {
  en: {
    cancelTitle: "Payment cancelled", cancel: "Nothing was charged. You can go back to Mosaik.",
    backMcp: "Done. You can close this tab: mosaik-mcp account shows the change within a minute.",
    paidMcp: "Your payment went through. The plan turns on by itself on the computer that opened this page, within a few seconds: you can close this tab. The licence key (for the Mosaik app) is shown there by mosaik-mcp account.",
    back: "Done. Go back to Mosaik: your plan updates there.", open: "Open Mosaik",
    badLink: "This link is not valid.", pendingTitle: "Payment pending", pending: "The payment is not confirmed yet. Reload this page in a moment.",
    thanks: "Thank you!", paid: "Your payment went through. Go back to Mosaik: it unlocks by itself.",
    key: "Your licence key, keep it (another phone, a reinstall):",
    betaTitle: "Mosaik beta", beta: "Your code <b>{code}</b> gives {days} days of Mosaik Premium, free, without a card. Open it in the app (installed on this phone).",
    betaNone: "This code doesn't exist or has ended.", betaOpen: "Open in Mosaik",
    legalTitle: "Legal notice", legalLead: "Mosaik is published by an individual established in Switzerland. Their name, postal address and e-mail address are shown below on request.",
    legalShow: "Show the legal notice", legalWait: "One moment…", legalFail: "They can't be shown right now. Try again later.",
    legalName: "Publisher", legalAddress: "Address", legalEmail: "E-mail", terms: "Terms of use", privacy: "Privacy policy",
  },
  fr: {
    cancelTitle: "Paiement annulé", cancel: "Rien n’a été débité. Vous pouvez retourner dans Mosaik.",
    backMcp: "C’est noté. Vous pouvez fermer cet onglet : mosaik-mcp account affiche le changement d’ici une minute.",
    paidMcp: "Votre paiement est passé. L’offre s’active d’elle-même sur l’ordinateur qui a ouvert cette page, en quelques secondes : vous pouvez fermer cet onglet. La clé de licence (pour l’application Mosaik) s’affiche sur cet ordinateur avec mosaik-mcp account.",
    back: "C’est noté. Retournez dans Mosaik : votre offre s’y met à jour.", open: "Ouvrir Mosaik",
    badLink: "Ce lien n’est pas valide.", pendingTitle: "Paiement en cours", pending: "Le paiement n’est pas encore confirmé. Rechargez cette page dans un instant.",
    thanks: "Merci !", paid: "Votre paiement est validé. Retournez dans Mosaik : il se débloque tout seul.",
    key: "Votre clé de licence, à garder (autre téléphone, réinstallation) :",
    betaTitle: "Bêta de Mosaik", beta: "Votre code <b>{code}</b> donne {days} jours de Mosaik Premium, gratuits, sans carte. Ouvrez-le dans l’app (installée sur ce téléphone).",
    betaNone: "Ce code n’existe pas ou a expiré.", betaOpen: "Ouvrir dans Mosaik",
    legalTitle: "Mentions légales", legalLead: "Mosaik est édité par une personne physique établie en Suisse. Son nom, son adresse postale et son adresse e-mail s’affichent ci-dessous sur demande.",
    legalShow: "Afficher les mentions légales", legalWait: "Un instant…", legalFail: "Impossible de les afficher maintenant. Réessayez plus tard.",
    legalName: "Éditeur", legalAddress: "Adresse", legalEmail: "E-mail", terms: "Conditions d’utilisation", privacy: "Politique de confidentialité",
  },
  de: {
    cancelTitle: "Zahlung abgebrochen", cancel: "Es wurde nichts berechnet. Du kannst zu Mosaik zurückkehren.",
    backMcp: "Erledigt. Du kannst diesen Tab schließen: mosaik-mcp account zeigt die Änderung innerhalb einer Minute.",
    paidMcp: "Deine Zahlung ist durchgegangen. Der Plan schaltet sich auf dem Computer, der diese Seite geöffnet hat, innerhalb weniger Sekunden von selbst ein: Du kannst diesen Tab schließen. Den Lizenzschlüssel (für die Mosaik-App) zeigt dort mosaik-mcp account.",
    back: "Erledigt. Kehre zu Mosaik zurück: Dein Tarif wird dort aktualisiert.", open: "Mosaik öffnen",
    badLink: "Dieser Link ist ungültig.", pendingTitle: "Zahlung ausstehend", pending: "Die Zahlung ist noch nicht bestätigt. Lade diese Seite gleich neu.",
    thanks: "Danke!", paid: "Deine Zahlung ist eingegangen. Kehre zu Mosaik zurück: Es wird von selbst freigeschaltet.",
    key: "Dein Lizenzschlüssel, bewahre ihn auf (anderes Telefon, Neuinstallation):",
    betaTitle: "Mosaik-Beta", beta: "Dein Code <b>{code}</b> gibt dir {days} Tage Mosaik Premium, kostenlos, ohne Karte. Öffne ihn in der App (auf diesem Telefon installiert).",
    betaNone: "Diesen Code gibt es nicht oder er ist abgelaufen.", betaOpen: "In Mosaik öffnen",
    legalTitle: "Impressum", legalLead: "Mosaik wird von einer in der Schweiz ansässigen Privatperson herausgegeben. Name, Postanschrift und E-Mail-Adresse werden unten auf Anfrage angezeigt.",
    legalShow: "Impressum anzeigen", legalWait: "Einen Moment…", legalFail: "Sie können gerade nicht angezeigt werden. Versuche es später noch einmal.",
    legalName: "Herausgeber", legalAddress: "Adresse", legalEmail: "E-Mail", terms: "Nutzungsbedingungen", privacy: "Datenschutzerklärung",
  },
  es: {
    cancelTitle: "Pago cancelado", cancel: "No se ha cobrado nada. Puedes volver a Mosaik.",
    backMcp: "Listo. Puedes cerrar esta pestaña: mosaik-mcp account muestra el cambio en menos de un minuto.",
    paidMcp: "Tu pago se ha realizado. El plan se activa solo en el ordenador que abrió esta página, en unos segundos: puedes cerrar esta pestaña. La clave de licencia (para la app Mosaik) la muestra allí mosaik-mcp account.",
    back: "Listo. Vuelve a Mosaik: tu plan se actualiza allí.", open: "Abrir Mosaik",
    badLink: "Este enlace no es válido.", pendingTitle: "Pago pendiente", pending: "El pago aún no está confirmado. Vuelve a cargar esta página en un momento.",
    thanks: "¡Gracias!", paid: "Tu pago se ha completado. Vuelve a Mosaik: se desbloquea solo.",
    key: "Tu clave de licencia, guárdala (otro teléfono, una reinstalación):",
    betaTitle: "Beta de Mosaik", beta: "Tu código <b>{code}</b> da {days} días de Mosaik Premium, gratis, sin tarjeta. Ábrelo en la app (instalada en este teléfono).",
    betaNone: "Este código no existe o ha caducado.", betaOpen: "Abrir en Mosaik",
    legalTitle: "Aviso legal", legalLead: "Mosaik lo publica una persona física establecida en Suiza. Su nombre, dirección postal y correo electrónico se muestran abajo a petición.",
    legalShow: "Mostrar el aviso legal", legalWait: "Un momento…", legalFail: "No se pueden mostrar ahora. Inténtalo más tarde.",
    legalName: "Editor", legalAddress: "Dirección", legalEmail: "Correo electrónico", terms: "Condiciones de uso", privacy: "Política de privacidad",
  },
  it: {
    cancelTitle: "Pagamento annullato", cancel: "Non è stato addebitato nulla. Puoi tornare a Mosaik.",
    backMcp: "Fatto. Puoi chiudere questa scheda: mosaik-mcp account mostra la modifica entro un minuto.",
    paidMcp: "Il pagamento è andato a buon fine. Il piano si attiva da solo sul computer che ha aperto questa pagina, in pochi secondi: puoi chiudere questa scheda. La chiave di licenza (per l’app Mosaik) la mostra lì mosaik-mcp account.",
    back: "Fatto. Torna a Mosaik: il tuo piano si aggiorna lì.", open: "Apri Mosaik",
    badLink: "Questo link non è valido.", pendingTitle: "Pagamento in corso", pending: "Il pagamento non è ancora confermato. Ricarica questa pagina tra un momento.",
    thanks: "Grazie!", paid: "Il tuo pagamento è andato a buon fine. Torna a Mosaik: si sblocca da solo.",
    key: "La tua chiave di licenza, conservala (altro telefono, reinstallazione):",
    betaTitle: "Beta di Mosaik", beta: "Il tuo codice <b>{code}</b> dà {days} giorni di Mosaik Premium, gratis, senza carta. Aprilo nell’app (installata su questo telefono).",
    betaNone: "Questo codice non esiste o è scaduto.", betaOpen: "Apri in Mosaik",
    legalTitle: "Note legali", legalLead: "Mosaik è pubblicato da una persona fisica con sede in Svizzera. Nome, indirizzo postale e indirizzo e-mail sono mostrati qui sotto su richiesta.",
    legalShow: "Mostra le note legali", legalWait: "Un momento…", legalFail: "Non possono essere mostrate ora. Riprova più tardi.",
    legalName: "Editore", legalAddress: "Indirizzo", legalEmail: "E-mail", terms: "Condizioni d’uso", privacy: "Informativa sulla privacy",
  },
  pt: {
    cancelTitle: "Pagamento cancelado", cancel: "Nada foi cobrado. Você pode voltar ao Mosaik.",
    backMcp: "Pronto. Pode fechar esta aba: mosaik-mcp account mostra a mudança em menos de um minuto.",
    paidMcp: "Seu pagamento foi concluído. O plano é ativado sozinho no computador que abriu esta página, em poucos segundos: pode fechar esta aba. A chave de licença (para o app Mosaik) aparece lá com mosaik-mcp account.",
    back: "Pronto. Volte ao Mosaik: seu plano é atualizado lá.", open: "Abrir o Mosaik",
    badLink: "Este link não é válido.", pendingTitle: "Pagamento pendente", pending: "O pagamento ainda não foi confirmado. Recarregue esta página daqui a pouco.",
    thanks: "Obrigado!", paid: "Seu pagamento foi aprovado. Volte ao Mosaik: ele é desbloqueado sozinho.",
    key: "Sua chave de licença, guarde-a (outro celular, uma reinstalação):",
    betaTitle: "Beta do Mosaik", beta: "Seu código <b>{code}</b> dá {days} dias de Mosaik Premium, grátis, sem cartão. Abra-o no app (instalado neste celular).",
    betaNone: "Este código não existe ou expirou.", betaOpen: "Abrir no Mosaik",
    legalTitle: "Aviso legal", legalLead: "O Mosaik é publicado por uma pessoa física estabelecida na Suíça. O nome, o endereço postal e o e-mail aparecem abaixo a pedido.",
    legalShow: "Mostrar o aviso legal", legalWait: "Um momento…", legalFail: "Não é possível mostrá-los agora. Tente mais tarde.",
    legalName: "Editor", legalAddress: "Endereço", legalEmail: "E-mail", terms: "Termos de uso", privacy: "Política de privacidade",
  },
}
