# Informes de errores y compilación desde el código fuente

¿Algo no funciona? Empieza por [Solución de problemas](troubleshooting.md) y después informa de ello.

## Informar de un error {#report-a-bug}

1. Abre **Configuración → Info → Diagnósticos**.
2. Elige **Informar de un error** para abrir el formulario en GitHub.
3. Explica qué hiciste, qué esperabas y qué pasó, revisa el texto y envíalo.

El formulario se rellena con tus versiones de CodeNomad y OpenCode, los sistemas y detalles de la aplicación. **Copiar al portapapeles** y **Descargar .txt** dan un informe más completo que puede contener rutas locales y direcciones de red: quita lo privado antes de adjuntarlo, y revisa que las capturas de pantalla y los registros no tengan secretos.

## Comunidad y versiones {#community}

| Dónde | Para qué |
| --- | --- |
| [Issues](https://github.com/NeuralNomadsAI/CodeNomad/issues) | Busca y después informa de un error o pide una función. |
| [Pull requests](https://github.com/NeuralNomadsAI/CodeNomad/pulls) | Sigue y propone cambios. |
| [Descargar](download.md) | Última versión estable. |
| [Todas las versiones](https://github.com/NeuralNomadsAI/CodeNomad/releases) | Versiones preliminares y notas de cada versión. |
| [Código fuente](https://github.com/NeuralNomadsAI/CodeNomad) | [Licencia MIT](../../../LICENSE). |

Para la configuración propia de OpenCode, consulta [la documentación de OpenCode](https://opencode.ai/v2/docs/).

## Compilar desde el código fuente {#build-from-source}

Clona la rama `dev` del [repositorio](https://github.com/NeuralNomadsAI/CodeNomad) y sigue [BUILD.md](../../../BUILD.md) para ver las herramientas y los comandos de cada plataforma.

### Compilar y validar {#build-and-validate}

Las comprobaciones que hay que ejecutar sobre un cambio están en [CONTRIBUTING.md](../../../CONTRIBUTING.md).

## Mapa de paquetes y contribuciones {#contribute}

Comenta primero tu idea en una issue y después abre una pull request contra `dev`, con las páginas de ayuda actualizadas si cambia el comportamiento. [CONTRIBUTING.md](../../../CONTRIBUTING.md) describe la estructura del proyecto.
