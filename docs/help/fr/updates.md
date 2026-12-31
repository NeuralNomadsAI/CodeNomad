# Mises à jour

Mettez CodeNomad à jour depuis l’application, et sachez ce qui change quand vous venez d’une version antérieure.

## Mettre à jour sur ordinateur ou Android {#desktop-update}

1. Enregistrez votre travail dans toutes les fenêtres.
2. Choisissez **Paramètres → Info → Mises à jour**, ou sur ordinateur **Aide → Rechercher des mises à jour…**.
3. Regardez la version proposée, puis choisissez **Installer et redémarrer**.

Sur Android, la première fois, autorisez CodeNomad à installer des applications sur la page qu’Android ouvre. Quand l’application se ferme, rouvrez-la.

Une mise à jour sur ordinateur ferme toutes les fenêtres et redémarre le serveur CodeNomad. OpenCode continue de tourner.

### Mettre à jour un autre ordinateur {#remote-update}

Laissez CodeNomad ouvert sur cet ordinateur. Sur l’appareil jumelé, ouvrez **Paramètres → Info**. Si **Serveur** apparaît, sélectionnez l’ordinateur. Vérifiez son nom et la version proposée, puis choisissez **Mettre à jour CodeNomad**. La connexion s’interrompt brièvement pendant le redémarrage de l’application sur l’ordinateur.

Sur une connexion lente, laissez l’ordinateur terminer le téléchargement. En cas de coupure, vérifiez la version installée avant de réessayer.

### Détails et limites {#update-details}

- CodeNomad vérifie la signature de ce qu’il installe.
- S’il ne peut pas installer la mise à jour lui-même, **Télécharger la mise à jour** ouvre la page de la version ; sur Android, c’est **Télécharger l’APK**.
- Sur iPhone et iPad, l’application recherche les versions du canal choisi contenant l’IPA non signé et ouvre la page de la version pour une réinstallation manuelle.
- Sous Linux, l’AppImage et son dossier doivent être accessibles en écriture et ne pas être des liens symboliques.

### Ce qu’envoie la recherche de mise à jour {#update-privacy}

Au démarrage, puis au plus une fois par jour, CodeNomad cherche une nouvelle version en passant par `updates.neuralnomadsai.org`, un service de NeuralNomadsAI hébergé par Cloudflare. Il envoie la version de CodeNomad, le flux de mises à jour, le système d’exploitation, et précise si la demande vient de l’application ou du serveur. Ces données servent uniquement à compter les versions utilisées : aucun identifiant, cookie, projet ou conversation n’est envoyé, et le service n’enregistre pas votre adresse IP, que Cloudflare voit comme pour tout site web. Les autres recherches, et celle-ci si le service ne répond pas, passent directement par GitHub.

## Choisir le flux de versions {#feed}

Dans **Paramètres → Info → Mises à jour**, réglez **Flux de mises à jour** sur **Versions stables**, **Préversions et versions stables** ou **Versions alpha (Rune)**, puis choisissez **Actualiser**. Vos données ne changent pas.

Sans choix, vous suivez le flux de la version que vous avez installée. Les préversions et les versions alpha servent aux essais, et peuvent être proposées avec un numéro de version inférieur au vôtre : lisez les notes de version et mettez d’abord à l’abri les brouillons importants.

## Mettre à jour depuis CodeNomad 2.0.x {#from-2-0}

CodeNomad 2.1 n’a besoin d’aucun plugin dans OpenCode. Il retire celui que les versions antérieures installaient et déplace vos [Missions](missions.md#lifetime) vers le serveur CodeNomad, une fois pour toutes.

Arrêtez tous les CodeNomad 2.0.x encore en marche, serveurs compris : d’ici là, les Missions ne sont pas déplacées et le plugin reste.

Si vous revenez à la 2.0.x :

- Elle montre les Missions telles qu’elles étaient à la mise à jour, en pause : reprenez celles que vous voulez. Ce qu’elles ont fait dans la 2.1 n’est pas reporté.
- Dès que vous modifiez un fournisseur vocal ou en choisissez un autre dans la 2.1, un CodeNomad plus ancien qui utilise la même configuration ne retrouve plus vos clés et vos modèles vocaux.

## Mettre à jour un serveur autonome {#standalone-update}

Arrêtez le serveur, lancez `codenomad-rs upgrade`, puis redémarrez-le avec les mêmes options. Voir [Mettre à jour un serveur autonome](server.md#maintenance) pour les canaux et les limites. Quand le serveur peut se mettre à jour depuis l’application, **Mettre à jour le serveur** apparaît sous **Paramètres → Info**.

## La maintenance d’OpenCode est à part {#opencode-separate}

Mettre CodeNomad à jour ne met pas à jour, ne redémarre pas et ne recharge pas OpenCode. Voir [Mettre à jour, redémarrer ou recharger](opencode.md#maintenance). Après un redémarrage, regardez la conversation avant de renvoyer quelque chose.
