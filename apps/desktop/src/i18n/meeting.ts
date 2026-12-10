// Strings of the « Une réunion » screen (MeetingScreen.tsx).
// Kept apart from messages.ts to limit merge conflicts; spread into it.

export const meetingFr = {
  "meeting.subtitle":
    "Enregistrez une visio (Teams, Meet, Zoom…) : votre voix et celle des participants sont enregistrées à part, puis transcrites sur cet ordinateur. Le compte rendu est ensuite rédigé par l'IA locale, sans Internet.",
  "meeting.demo": "Aperçu hors de l'application : l'enregistrement est simulé.",
  "meeting.form.title": "Titre",
  "meeting.form.profile": "Langue parlée",
  "meeting.form.tip":
    "Lancez l'enregistrement au début de l'appel. Avec un casque ou des écouteurs, le micro ne capte pas le son des haut-parleurs : la transcription est plus propre.",
  "meeting.form.consent": "Prévenez les participants que la réunion est enregistrée.",
  "meeting.record": "Démarrer l'enregistrement",
  "meeting.handsFree":
    "Ce micro ressemble à un casque Bluetooth en mode « mains libres » (AirPods, casque…) : votre voix sera enregistrée en basse qualité et moins bien transcrite. Le micro intégré du PC ou un micro USB donne de meilleurs résultats.",
  "meeting.state.recording": "Enregistrement",
  "meeting.state.paused": "En pause",
  "meeting.resume": "Reprendre",
  "meeting.track.mic": "Votre voix",
  "meeting.track.system": "Les participants (son de l'ordinateur)",
  "meeting.track.none": "non enregistré",
  "meeting.track.level": "Niveau : {name}",
  "meeting.recording.hint":
    "Pas de texte pendant la réunion : la transcription commence quand vous cliquez sur « Terminer ». Vous pouvez réduire cette fenêtre, l'enregistrement continue.",
  "meeting.paused.hint": "En pause : rien n'est enregistré jusqu'à ce que vous repreniez.",
  "meeting.transcribing": "Transcription de la réunion",
  "meeting.step.models": "Chargement des modèles",
  "meeting.step.transcribe_mic": "Transcription de votre voix",
  "meeting.step.transcribe_system": "Transcription des participants",
  "meeting.step.save": "Assemblage et enregistrement",
  "meeting.cancel": "Annuler",
  "meeting.done.title": "La réunion est transcrite",
  "meeting.done.body": "{count} passages. Le compte rendu s'écrit dans l'écran suivant.",
  "meeting.done.open": "Ouvrir le compte rendu",
  "meeting.new": "Nouvelle réunion",
  "meeting.failed.title": "La transcription n'a pas abouti",
  "meeting.cancelled.title": "Transcription annulée",
  "meeting.cancelled.body": "L'enregistrement est conservé : vous pouvez relancer la transcription.",
  "meeting.retry": "Relancer la transcription",
  "meeting.folder": "Fichiers audio : {path}",
} as const;

export const meetingEn: Record<keyof typeof meetingFr, string> = {
  "meeting.subtitle":
    "Record a video call (Teams, Meet, Zoom…): your voice and the participants' are recorded separately, then transcribed on this computer. The local AI then writes the minutes, without Internet.",
  "meeting.demo": "Preview outside the app: the recording is simulated.",
  "meeting.form.title": "Title",
  "meeting.form.profile": "Spoken language",
  "meeting.form.tip":
    "Start recording when the call begins. With a headset or earphones, the microphone does not pick up the loudspeakers: the transcript is cleaner.",
  "meeting.form.consent": "Tell the participants that the meeting is recorded.",
  "meeting.record": "Start recording",
  "meeting.handsFree":
    "This looks like a Bluetooth headset in hands-free mode (AirPods, headset…): your voice will be recorded in low quality and transcribed less accurately. The PC's built-in microphone or a USB microphone gives better results.",
  "meeting.state.recording": "Recording",
  "meeting.state.paused": "Paused",
  "meeting.resume": "Resume",
  "meeting.track.mic": "Your voice",
  "meeting.track.system": "The participants (computer sound)",
  "meeting.track.none": "not recorded",
  "meeting.track.level": "Level: {name}",
  "meeting.recording.hint":
    "No text during the meeting: the transcription starts when you click « Finish ». You can minimise this window, the recording goes on.",
  "meeting.paused.hint": "Paused: nothing is recorded until you resume.",
  "meeting.transcribing": "Transcribing the meeting",
  "meeting.step.models": "Loading the models",
  "meeting.step.transcribe_mic": "Transcribing your voice",
  "meeting.step.transcribe_system": "Transcribing the participants",
  "meeting.step.save": "Merging and saving",
  "meeting.cancel": "Cancel",
  "meeting.done.title": "The meeting is transcribed",
  "meeting.done.body": "{count} passages. The minutes are written on the next screen.",
  "meeting.done.open": "Open the minutes",
  "meeting.new": "New meeting",
  "meeting.failed.title": "The transcription did not complete",
  "meeting.cancelled.title": "Transcription cancelled",
  "meeting.cancelled.body": "The recording is kept: you can start the transcription again.",
  "meeting.retry": "Transcribe again",
  "meeting.folder": "Audio files: {path}",
};
