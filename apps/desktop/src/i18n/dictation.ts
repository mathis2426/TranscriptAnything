// Strings of the real dictation settings (microphone, correction mode, local
// AI cleaning) and of the preview pill. Kept apart from messages.ts to limit
// merge conflicts; spread into it. Plain words for a non-technical user.

export const dictationFr = {
  "liveSession.mic": "Micro",
  "liveSession.mic.default": "Micro par défaut du système",
  "liveSession.mic.defaultNamed": "Micro par défaut du système ({name})",
  "liveSession.mic.absent": "{name} (débranché)",
  "liveSession.mic.refresh": "Actualiser la liste des micros",
  "liveSession.mic.handsFree":
    "Ce micro ressemble à un casque Bluetooth en mode « mains libres » (AirPods, casque…). Le son y est transmis en basse qualité : la dictée sera moins précise. Le micro intégré du PC ou un micro USB donne de meilleurs résultats.",
  "liveSession.mic.none": "Aucun micro détecté.",
  "liveSession.level": "Niveau du micro",
  "liveSession.level.quiet":
    "Le son est très faible : rapprochez-vous du micro ou montez son volume dans les paramètres de son de Windows.",
  "liveSession.level.ok": "Le micro vous entend.",
  "liveSession.correction": "Correction",
  "liveSession.correction.raw": "Brut",
  "liveSession.correction.clean": "Propre",
  "liveSession.correction.rewrite": "Reformulé",
  "liveSession.correction.rawHint": "Mot pour mot, sans retouche (ni hésitations retirées ni « efface ça »).",
  "liveSession.correction.cleanHint":
    "Ponctuation, hésitations retirées et auto-corrections appliquées (« lundi, non pardon, mardi » → « mardi »).",
  "liveSession.correction.rewriteHint": "Phrase réécrite, même sens.",
  "liveSession.correction.rewriteUnavailable":
    "Pas encore disponible : le nettoyage local ne fait que retirer des mots, il ne réécrit jamais vos phrases.",
  "liveSession.cleaning.llm": "Nettoyage par IA locale : {model} ({placement}).",
  "liveSession.cleaning.rules": "Nettoyage : règles seules ({reason}).",
  "liveSession.cleaning.rulesShort": "Nettoyage : règles seules (hésitations, répétitions, « efface ça »).",
  "liveSession.cleaning.howTo":
    "Pour retirer aussi les auto-corrections (« lundi, non pardon, mardi »), téléchargez le moteur d'IA locale et le modèle de nettoyage avec le bouton « Télécharger les modèles manquants ».",
  "liveSession.cleaning.atLoad": "Nettoyage par IA locale : démarre avec les moteurs.",
  "liveSession.model.optional": "facultatif",
  "liveSession.role.cleaning": "Nettoyage par IA locale",
  "liveSession.role.llm_runtime": "Moteur d'IA locale",
  "overlay.cancel": "annuler",
  "overlay.escKey": "Échap",
  "overlay.modes": "Mode de correction",
};

export type DictationMessageKey = keyof typeof dictationFr;

export const dictationEn: Record<DictationMessageKey, string> = {
  "liveSession.mic": "Microphone",
  "liveSession.mic.default": "System default microphone",
  "liveSession.mic.defaultNamed": "System default microphone ({name})",
  "liveSession.mic.absent": "{name} (unplugged)",
  "liveSession.mic.refresh": "Refresh the microphone list",
  "liveSession.mic.handsFree":
    "This looks like a Bluetooth headset in hands-free mode (AirPods, headset…). Its sound is sent in low quality: dictation will be less accurate. The PC's built-in microphone or a USB microphone gives better results.",
  "liveSession.mic.none": "No microphone found.",
  "liveSession.level": "Microphone level",
  "liveSession.level.quiet":
    "The sound is very quiet: move closer to the microphone or raise its volume in the Windows sound settings.",
  "liveSession.level.ok": "The microphone hears you.",
  "liveSession.correction": "Correction",
  "liveSession.correction.raw": "Raw",
  "liveSession.correction.clean": "Clean",
  "liveSession.correction.rewrite": "Rewritten",
  "liveSession.correction.rawHint": "Word for word, untouched (no hesitation removed, no “scratch that”).",
  "liveSession.correction.cleanHint":
    "Punctuation, hesitations removed and self-corrections applied (“Monday, no sorry, Tuesday” → “Tuesday”).",
  "liveSession.correction.rewriteHint": "Sentence rewritten, same meaning.",
  "liveSession.correction.rewriteUnavailable":
    "Not available yet: local cleaning only removes words, it never rewrites your sentences.",
  "liveSession.cleaning.llm": "Local AI cleaning: {model} ({placement}).",
  "liveSession.cleaning.rules": "Cleaning: rules only ({reason}).",
  "liveSession.cleaning.rulesShort": "Cleaning: rules only (hesitations, repetitions, “scratch that”).",
  "liveSession.cleaning.howTo":
    "To also remove self-corrections (“Monday, no sorry, Tuesday”), download the local AI engine and the cleaning model with the “Download the missing models” button.",
  "liveSession.cleaning.atLoad": "Local AI cleaning: starts with the engines.",
  "liveSession.model.optional": "optional",
  "liveSession.role.cleaning": "Local AI cleaning",
  "liveSession.role.llm_runtime": "Local AI engine",
  "overlay.cancel": "cancel",
  "overlay.escKey": "Esc",
  "overlay.modes": "Correction mode",
};
