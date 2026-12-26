# Code et données de tiers

- **OpenRGB** (GPL-2.0-or-later) : les protocoles de `src/devices.rs`, `src/bus.rs` et `src/universal.rs` sont établis d'après ses sources. La partie LampArray suit des fichiers sous GPL-2.0-only : Filament est donc distribué sous GPL-2.0. <https://gitlab.com/CalcProgrammer1/OpenRGB>
- **PawnIO.Modules** (LGPL-2.1) : `src/SmbusPIIX4.bin` est le module d'accès au bus mémoire AMD, repris sans modification de la copie fournie par OpenRGB. Sources et licence : <https://github.com/namazso/PawnIO.Modules>
- **PawnIO** n'est pas inclus et doit être installé séparément : <https://pawnio.eu/>
- Des séquences de commande ont été vérifiées en observant le comportement des modules d'appareils de SignalRGB. Aucun de leurs fichiers n'est inclus.

Filament n'est lié à aucune des marques citées.
