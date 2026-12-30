FROM node:20-alpine AS build
WORKDIR /app
COPY --from=build /app/dist ./dist # c
RUN npm ci && npm run build
ENV A=1 B="$HOME" C=${X}
CMD ["node", "server.js"]
