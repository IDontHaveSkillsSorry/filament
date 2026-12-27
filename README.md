<p align="center"><img src="docs/banniere.svg" alt="Filament : tout le RGB de votre PC, sans le poids. Six tubes montrent la carte mère, le GPU, la RAM, le boîtier non piloté, le clavier et la souris." width="100%"></p>

<p align="center"><b>Tout le RGB de votre PC, sans le poids.</b><br>
Une application Windows légère, écrite en Rust, pour les composants et les périphériques.</p>

<p align="center"><a href="../../releases/latest"><b>Télécharger pour Windows</b></a></p>

![La fenêtre de Filament : chaque élément RGB est un tube lumineux](docs/app.png)

Chaque élément RGB est un tube. Cliquez pour le choisir, glissez vers le haut ou le bas pour régler sa luminosité, double-cliquez pour l'allumer ou l'éteindre.

- **Vous choisissez ce qui est piloté.** Tout est désactivé au départ. L'éclairage d'un élément n'est jamais modifié tant que vous ne l'avez pas activé.
- **Jusqu'à 8 effets par élément**, avec couleur, luminosité et vitesse.
- **6 ambiances** à appliquer d'un clic, avec aperçu au survol.
- **La fenêtre disparaît vraiment.** La fermer libère l'interface : seul le petit moteur reste près de l'horloge.

![Le menu des ambiances](docs/ambiances.png)

## Consommation

Mesures faites sur un seul PC. La ligne « 4 barrettes de RAM » vient de la version actuelle, les autres d’une version antérieure à la prise en charge de la RAM et de la carte graphique.

| Situation | Mémoire privée | Processeur |
|---|---|---|
| En fond, couleurs fixes | 2,6 Mo | 0 % |
| En fond, clavier animé | 2,5 Mo | 0,02 % |
| En fond, 4 barrettes de RAM animées | 11 Mo | 1 % |
| Fenêtre ouverte | 241 Mo | 2,3 % |

## Matériel pris en charge

Filament vise les composants et périphériques RGB de toutes les marques, par trois voies.

| Voie | Appareils | À faire |
|---|---|---|
| **Éclairage dynamique de Windows 11** | Tout appareil compatible, quelle que soit la marque | Rien, ils apparaissent tout seuls |
| **OpenRGB** | [Des centaines de modèles](https://openrgb.org/devices.html) : cartes mères, RAM, cartes graphiques, ventilateurs, claviers, souris, casques | Installer [OpenRGB](https://openrgb.org/releases.html), puis activer **Reconnaître plus de matériel** dans les réglages |
| **Pilotes intégrés** | Les modèles listés plus bas, sans autre logiciel | Rien |

Filament démarre OpenRGB en arrière-plan, sans fenêtre, et l'arrête en quittant. À savoir :

- chaque appareil reconnu par OpenRGB forme un seul élément, et doit avoir un mode direct ou fixe ;
- à son démarrage, OpenRGB contacte tous les appareils qu'il trouve, même ceux que vous ne pilotez pas. C'est pourquoi l'option est désactivée au départ ;
- certaines cartes mères et barrettes de RAM demandent en plus [PawnIO](https://pawnio.eu/) et les droits administrateur ;
- cette voie a été essayée avec un serveur simulé, pas encore avec un vrai OpenRGB.

<details>
<summary><b>Modèles des pilotes intégrés</b></summary>

| Appareil | Éléments | Condition | Essayé en vrai |
|---|---|---|---|
| MSI B550-A PRO (MS-7C56) | Carte, JRGB, ARGB 1 et 2 | | Oui |
| MSI RTX 3060 Gaming X Trio LHR | Carte graphique | Pilote NVIDIA | Oui |
| Corsair Vengeance RGB PRO, sur carte mère AMD | Chaque barrette | PawnIO et droits administrateur | Oui |
| Corsair Lighting Node PRO | 2 canaux | | Oui |
| Corsair Lighting Node CORE, Commander PRO, LS100, LT100, Obsidian 1000D, SPEC-OMEGA RGB | 1 ou 2 canaux | | Non, même protocole |
| SteelSeries Apex Pro TKL Gen 3 | Clavier | | Oui |
| Logitech G502 HERO | DPI, logo | | Oui |
| Autres appareils Logitech filaires annonçant la fonction HID++ `0x8070` | Selon l'appareil | | Non, même protocole |

</details>

Un appareil manque encore ? Ouvrez une [demande](https://github.com/IDontHaveSkillsSorry/filament/issues) avec son nom exact.

## Installation

1. Téléchargez l'exécutable depuis les [versions publiées](../../releases/latest), placez-le dans un dossier fixe, puis lancez-le. Il n'est pas signé : Windows peut afficher un avertissement.
2. Pour la RAM, installez PawnIO, puis acceptez **Toujours lancer en administrateur** quand Filament le propose. L'option reste disponible dans les réglages.

Fermez les autres logiciels RGB (SignalRGB, iCUE, MSI Center, G HUB) : ils peuvent reprendre la main sur les mêmes appareils.

## Limites connues

- Pour garder la couleur de la RAM après un redémarrage du PC, activez « Lancer avec Windows » et « Toujours en administrateur ».
- « Toujours en administrateur » copie Filament dans `Program Files\Filament` et crée deux tâches planifiées. Le désactiver retire les tâches ; la copie peut ensuite être supprimée à la main. Une version portable d'OpenRGB placée à côté de l'ancien exécutable n'est alors plus trouvée : installez OpenRGB dans `Program Files`.
- Certains anti-triche peuvent refuser les pilotes comme PawnIO. La compatibilité avec Vanguard n'est pas vérifiée.
- Le contrôle du RGB passe par des protocoles non documentés par les fabricants. Utilisez Filament à vos risques.

Filament n'utilise pas les commandes d'enregistrement permanent de la carte mère et de la carte graphique. Pour la RAM, seules les adresses d'éclairage `0x58` à `0x5F` sont accessibles.

## Compiler

Il faut [Rust](https://rustup.rs/) et les outils de compilation C++ de Visual Studio.

```
cargo build --release
cargo test
```

`cargo test live_ -- --ignored` essaie les vrais appareils et change leur éclairage pendant quelques secondes.

## Licence

[GPL-2.0](LICENSE). Les protocoles viennent en grande partie du travail d'[OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB). Détails dans [TIERS.md](TIERS.md).
