import { Plugin } from "@opencode/plugin"
import { Rpc } from "@opencode/plugin/rpc"
import { messageTargetSchema, pruneRequestSchema, pruneResultSchema, pruningRpcDefinition } from "./contract"
import { previewContent } from "./planner"
import { readPruningPreview } from "./preview-store"
import { pruneBoundMessage, trimBoundHistory } from "./service"
import { previewTrim, trimInput, trimPreviewInput, trimPreviewResult } from "./trim"
import { pruningDatabasePath } from "./database-path"
import { readLocationRef, sameLocation } from "./location"
import { historyQuerySchema, historyNativeResultSchema, pruneBatchSchema, pruneKindBatchSchema, pruneBatchResultSchema } from "./history-contract"
import { queryBoundHistory, pruneBoundBatch } from "./history-service"
import { navigationWindowFilteredInputSchema, navigationWindowInputSchema, navigationWindowResultSchema, outlineInputSchema, outlineLayoutResultSchema, outlineLayoutToolsResultSchema, outlineResultSchema, outlinePreviewInputSchema, outlinePreviewResultSchema, sessionAttachmentInputSchema, sessionAttachmentResultSchema } from "./navigation-contract"
import { readOutlinePreviews } from "./outline-preview"
import { readNavigationWindow, readSessionOutline } from "./navigation-store"
import { withHistoryDatabase } from "./history-database"
import { assetsInputSchema, assetsResultSchema, assetReadInputSchema, assetReadResultSchema } from "./assets-contract"
import { listSessionAssets, readSessionAsset } from "./assets-store"
import { imageReadInputSchema, imageReadResultSchema, imageReferenceInputSchema, imageReferenceResultSchema, imagesConversationNativeInputSchema,
  imagesConversationResultSchema, imagesInputSchema, imagesResultSchema } from "./assets-gallery-contract"
import { galleryImageReference, listGalleryImages, readGalleryImage } from "./assets-gallery"
import { imagesConversationRpc } from "./assets-conversation"
import { historyRankedInputSchema, historyRankedResultSchema } from "./history-ranked-contract"
import { queryBoundRankedHistory, registerSessionSearch } from "./history-ranked-service"
import { readStoredUserFile } from "./user-files"

export const SessionPruningRpc = Rpc.define({ ...pruningRpcDefinition, methods: {
  ...pruningRpcDefinition.methods,
  history: { input: historyQuerySchema, output: historyNativeResultSchema },
  historyRanked: { input: historyRankedInputSchema, output: historyRankedResultSchema },
  pruneBatch: { input: pruneBatchSchema, output: pruneBatchResultSchema },
  pruneKindBatch: { input: pruneKindBatchSchema, output: pruneBatchResultSchema },
  previewTrim: { input: trimPreviewInput, output: trimPreviewResult },
  trimHistory: { input: trimInput, output: pruneResultSchema },
  window: { input: navigationWindowInputSchema, output: navigationWindowResultSchema },
  windowUserFilesV1: { input: navigationWindowInputSchema, output: navigationWindowResultSchema },
  windowFilteredV1: { input: navigationWindowFilteredInputSchema, output: navigationWindowResultSchema },
  sessionAttachment: { input: sessionAttachmentInputSchema, output: sessionAttachmentResultSchema },
  outline: { input: outlineInputSchema, output: outlineResultSchema },
  // Versioned rather than extending `outline`, whose older callers reject new keys.
  outlineLayout: { input: outlineInputSchema, output: outlineLayoutResultSchema },
  outlineLayoutToolsV1: { input: outlineInputSchema, output: outlineLayoutToolsResultSchema },
  outlinePreview: { input: outlinePreviewInputSchema, output: outlinePreviewResultSchema },
  assets: { input: assetsInputSchema, output: assetsResultSchema },
  assetRead: { input: assetReadInputSchema, output: assetReadResultSchema },
  images: { input: imagesInputSchema, output: imagesResultSchema },
  imageRead: { input: imageReadInputSchema, output: imageReadResultSchema },
  imageReference: { input: imageReferenceInputSchema, output: imageReferenceResultSchema },
  imagesConversation: { input: imagesConversationNativeInputSchema, output: imagesConversationResultSchema },
} })

// Native local-plugin entry point. Only a user's pruning RPC changes content.
export default Plugin.define({
  id: "codenomad",
  async setup(ctx) {
    const readOpts = { reuseBinding: true } as const
    const registration = await ctx.rpc.register(SessionPruningRpc, {
      assets: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => listSessionAssets(db, scope, input.cursor, call.signal), readOpts),
      assetRead: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readSessionAsset(db, scope, input.target, call.signal), readOpts),
      images: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => listGalleryImages(db, scope, input.cursor, input.prompts === true, call.signal), readOpts),
      imageRead: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readGalleryImage(db, scope, input.target, call.signal), readOpts),
      imageReference: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => galleryImageReference(db, scope, input.target, call.signal), readOpts),
      imagesConversation: (input, call) => imagesConversationRpc(ctx, input, call.signal),
      window: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readNavigationWindow(db, scope, input.target, call.signal), readOpts),
      windowUserFilesV1: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readNavigationWindow(db, scope, input.target, call.signal, true), readOpts),
      windowFilteredV1: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readNavigationWindow(db, scope, input.target, call.signal, input.referenceFiles === true, input.filter), readOpts),
      sessionAttachment: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        async (db, scope) => readStoredUserFile(db, scope, input, call.signal), readOpts),
      outline: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readSessionOutline(db, scope, input.cursor, call.signal, input.after, input.known), readOpts),
      outlineLayout: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readSessionOutline(db, scope, input.cursor, call.signal, input.after, input.known, true), readOpts),
      outlineLayoutToolsV1: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readSessionOutline(db, scope, input.cursor, call.signal, input.after, input.known, "tools"), readOpts),
      outlinePreview: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => readOutlinePreviews(db, scope, input.messageIDs, call.signal), readOpts),
      history: (input, call) => queryBoundHistory(ctx, input, call.signal),
      historyRanked: (input, call) => queryBoundRankedHistory(ctx, input, call.signal),
      pruneBatch: (input, call) => pruneBoundBatch(ctx, input, call.signal, async (sessionID, result) => {
        await registration.events.emit("pruned", { sessionID, messageID: result.messageID, revision: result.revision })
      }),
      pruneKindBatch: (input, call) => pruneBoundBatch(ctx, input, call.signal, async (sessionID, result) => {
        await registration.events.emit("pruned", { sessionID, messageID: result.messageID, revision: result.revision })
      }, undefined, true),
      previewTrim: (input, call) => withHistoryDatabase(ctx, input.sessionID, call.signal,
        (db, scope) => previewTrim(db, scope, call.signal), readOpts),
      trimHistory: async (input, call) => {
        const request = trimInput.parse(input)
        const result = await trimBoundHistory(ctx, request, call.signal)
        if (result.status === "pruned") await registration.events.emit("pruned", {
          sessionID: request.sessionID, messageID: result.messageID, revision: result.revision,
        }).catch(() => {})
        return result
      },
      preview: async (input) => {
        const target = messageTargetSchema.parse(input)
        const session = await ctx.session.get({ sessionID: target.sessionID })
        // Location membership must be checked again inside the plugin: clients
        // other than CodeNomad may invoke this RPC directly.
        const location = readLocationRef(session.location)
        if (!sameLocation(location, readLocationRef(ctx.location)) || session.projectID !== ctx.location.project.id) {
          return { status: "blocked", reason: "not_deletable" } as const
        }
        // The pinned plugin SessionDomain does not expose session.message. Read
        // the explicit DB in query-only mode, including pre-compaction history.
        const stored = await readPruningPreview(pruningDatabasePath(ctx.options.databasePath, ctx.app.channel), target, location, session.projectID)
        const preview = stored?.status === "ok" ? previewContent(stored.data)
          : { status: "blocked", reason: stored?.status === "unsupported" ? "unsupported_storage" : "unavailable" } as const
        return preview.status === "preview"
          ? { ...preview, liveMutation: true }
          : preview
      },
      prune: async (input, call) => {
        pruneRequestSchema.parse(input)
        const result = await pruneBoundMessage(ctx, input, call.signal)
        if (result.status === "pruned") {
          // Retrying the same input returns its atomic receipt and re-emits the
          // notification. An emission failure cannot undo a committed write.
          await registration.events.emit("pruned", {
            sessionID: input.sessionID, messageID: input.messageID, revision: result.revision,
          }).catch(() => {})
        }
        return result
      },
    })
    try {
      const tools = await registerSessionSearch(ctx)
      return async () => { await Promise.all([tools.dispose(), registration.dispose()]) }
    } catch (error) {
      await registration.dispose()
      throw error
    }
  },
})
