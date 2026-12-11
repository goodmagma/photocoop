# The hen in the app: report

The hen of the logo now shows up in six places, to make PhotoCoop a little more playful. Design
notes are in [`design.md`](design.md), section "The hen".

## What was done

- **One component**, `src/hen.tsx`: the hen drawn once (body, wing, head, camera round her
  neck) and six scenes made of it, as SVG with SMIL animations. No new dependency.
- **Reading the phone**: in place of the round spinner, the hen pecks three grains on the left,
  walks to the right, looks around while the grains come back, then walks back.
- **Copying**: the progress bar becomes a path to a coop. The hen walks along it with a photo in
  her beak, at the place of the real progress, and stops in front of the door at the end.
  Paused, the bar turns pale.
- **Copy finished**: the hen jumps for joy with sparkles. When some files had problems, the
  ruffled hen is shown instead; a stopped copy keeps the pause icon.
- **Empty archive and no folders yet**: the hen dozes on an empty nest, with z's.
- **No phone found**: the hen looks at an unplugged cable, with a question mark, above the
  steps to connect the phone.
- **Errors** (reading or copying failed): the hen shakes, ruffled, and loses a feather.
- **Less motion**: with `prefers-reduced-motion` (Windows: "Animation effects" off) the hens
  stand still and the walker on the copy bar jumps without sliding.
- **Texts**: "Fatto! {items} al sicuro nel pollaio" and "Il nido è ancora vuoto", in all six
  languages.
- The screens that delete from the phone have no hen.

## Automated checks

| Check | Result |
| --- | --- |
| `npx tsc --noEmit` | clean: every language has every text |
| `npm run build` | passes |
| Rust | not changed |

## Manual tests (Windows 11, demo phone, separate profile)

| Test | Result |
| --- | --- |
| The six scenes on one page, light and dark | all drawn; the cable was too dark on the dark theme and was made lighter |
| Copy screen at 40% and at 100%, light and dark | the hen walks with the bar; at 100% she stood on the coop, now she stops at the door |
| Copy of 15 photos from the demo phone | summary with the jumping hen and "Fatto! 15 foto e video al sicuro nel pollaio" |
| Empty archive | sleeping hen on the nest, "Il nido è ancora vuoto" |
| Tab "Cartelle" with no folders, dark | sleeping hen on the nest |
| Source screen with no phone | puzzled hen above the steps |
| Reduced motion emulated on and off | 6 animations in the nest scene, none with reduced motion |
| Console | no errors |

## Not tested

- The real phone was not touched.
- The reading and copying scenes in a real, slow copy: with the demo phone both last less than a
  second, so they were checked on a test page that renders the real copy screen.
- Linux and macOS: SMIL works in WebKit, but it was only built by CI.

## Known limits

- On the computer used for the tests the Windows setting "Animation effects" is off, so the hens
  stand still there. Turning it on (Settings, Accessibility, Visual effects) makes them move.
- The new texts in German, Spanish, French and Portuguese were translated by AI.
